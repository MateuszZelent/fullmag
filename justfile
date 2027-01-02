# The storage shell resolves and prepares project-owned paths before each
# recipe body. A plain dependency cannot export its environment to the next
# recipe shell, while this boundary covers historical manual recipes and
# nested `bash -lc` commands.
set shell := ["bash", "scripts/just_storage_shell.sh"]
set windows-shell := ["C:\\Program Files\\Git\\bin\\bash.exe", "scripts/just_storage_shell.sh"]

repo_root := justfile_directory()
storage_python := if os() == "windows" { "python" } else { "python3" }
local_bin := repo_root + "/.fullmag/local/bin"
repo_python := repo_root + "/.fullmag/local/python/bin/python"
local_web_root := repo_root + "/.fullmag/local/web"
control_room_static_out := repo_root + "/apps/control-room/out"

default:
    @just --list

help:
    @just --list

# Read-only storage inspection does not initialize the project marker.  Build
# and run recipes are executed through scripts/just_storage_shell.sh below.
storage-info:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" resolve --repo-root "{{repo_root}}" --format json

# Queue native-mpi desktop archives from master in GitHub Actions without publishing.
release platform="both":
    @{{storage_python}} -B scripts/ci/dispatch_desktop_release.py {{if platform =~ '^(both|linux|windows)$' { quote(platform) } else { error("Usage: just release [windows|linux|both]") } }}

# Build the dependency toolchain for direct Compose development, without enrollment.
docker-dev-toolchain:
    @{{storage_python}} "{{repo_root}}/scripts/bootstrap_docker_toolchain.py" --repo-root "{{repo_root}}" --direct-development

# Prepare image-owned DEV helpers through BuildKit without host contexts.
docker-dev-images:
    @{{storage_python}} "{{repo_root}}/scripts/bootstrap_docker_toolchain.py" --repo-root "{{repo_root}}" --direct-development --prepare-development-images

# Retire a stopped group only with authenticated native drain; never start replacements.
docker-dev-retire-stopped attempt config_sha256 source_root port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --fresh-state --retire-only

# Cold quarantine one failed terminal snapshot without claiming a native drain.
docker-dev-quarantine-failed-bootstrap source_root operation_attempt recovery_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" quarantine-failed-bootstrap --source-root {{quote(source_root)}} --operation-attempt {{quote(operation_attempt)}} --recovery-id {{quote(recovery_id)}}{{if apply == "true" { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Cold quarantine one stopped failed-diagnostic empty-store namespace without claiming a native drain.
docker-dev-quarantine-failed-diagnostic source_root attempt config_sha256 recovery_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" quarantine-failed-diagnostic --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --recovery-id {{quote(recovery_id)}}{{if apply == "true" { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Additive reconciliation of one private package omitted by a completed retirement.
docker-dev-reconcile-completed-cache registry volume recovery_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" reconcile-completed-cache --registry {{quote(registry)}} --volume {{quote(volume)}} --recovery-id {{quote(recovery_id)}}{{if apply == "true" { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Start or reconcile the selected two-service group; reuse matching sources and caches.
# The source parameter selects the main checkout or a registered worktree.
docker-dev-prepare-readonly-result-archive source_root review review_sha256 preview="true":
    @{{storage_python}} "{{repo_root}}/scripts/docker_readonly_result_archive.py" --source-root {{quote(source_root)}} --review {{quote(review)}} --review-sha256 {{quote(review_sha256)}}{{if preview == "true" { " --preview" } else if preview == "false" { "" } else { error("preview must be true or false") } }}

docker-dev-recreate-readonly-results attempt config_sha256 source_root archive_request archive_request_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --readonly-result-archive-request {{quote(archive_request)}} --readonly-result-archive-request-sha256 {{quote(archive_request_sha256)}}

docker-dev source_root="" port="" script="" gpu_access="auto" native_contract="" network_subnet="" mcp_profile="" mcp_wire_profile="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" up {{if port == "" { "" } else { "--port " + quote(port) } }} --gpu-access {{quote(gpu_access)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }} {{if script == "" { "" } else { "--script " + quote(script) } }} {{if native_contract == "" { "" } else { "--native-contract " + quote(native_contract) } }} {{if network_subnet == "" { "" } else { "--network-subnet " + quote(network_subnet) } }} {{if mcp_profile == "" { "" } else { "--mcp-profile " + quote(mcp_profile) } }} {{if mcp_wire_profile == "" { "" } else { "--mcp-wire-profile " + quote(mcp_wire_profile) } }}

# Remember an account for trusted local Docker DEV checkouts on Windows or WSL.
microlab-login:
    @{{storage_python}} -B "{{repo_root}}/scripts/microlab_device.py" login

# Remove the current Windows user's saved credential for future DEV launches.
microlab-forget:
    @{{storage_python}} -B "{{repo_root}}/scripts/microlab_device.py" forget

# Run a managed console session in the selected Docker DEV group.
# Two arguments use GUI mode; prefix gui or headless to choose explicitly.
fullmag mode_or_source source_or_script script="" port="" gpu_access="auto":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_console.py" --repo-root "{{repo_root}}" --mode-or-source {{quote(mode_or_source)}} --source-or-script {{quote(source_or_script)}} --script {{quote(script)}}{{if port == "" { "" } else { " --port " + quote(port) } }} --gpu-access {{quote(gpu_access)}}

# Ensure the persistent DEV services, then execute exactly one explicit script.
# Execution stays attached until terminal; API/frontend and caches stay up.
fullmag-dev-container script source_root="" port="" gpu_access="auto":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" up {{if port == "" { "" } else { "--port " + quote(port) } }} --gpu-access {{quote(gpu_access)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" run-script --script {{quote(script)}} {{if port == "" { "" } else { "--port " + quote(port) } }} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}

# Codegen through the already-running services; no Compose lifecycle operation.
docker-dev-codegen source_root="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" codegen-openapi {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}
# Preserve and stop an empty pre-owner GPU-probe failure; no native drain is claimed.
docker-dev-stop-preowner-probe attempt resume_attempt config_sha256 source_root image_id port="3197" apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" stop-preowner-probe-volume --attempt {{quote(attempt)}} --resume-attempt {{quote(resume_attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --port {{quote(port)}}{{if apply == "true" { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

docker-dev-stop-iteration-gpu-timeout attempt iteration_attempt config_sha256 source_root image_id port="3197" apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" stop-preowner-probe-volume --attempt {{quote(attempt)}} --iteration-attempt {{quote(iteration_attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --port {{quote(port)}}{{if apply == "true" { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Stop only a pinned supervisor whose failed admission already reaped the API.
docker-dev-stop-failed source_root container_id image_id process_receipt_sha256 terminal_only="false" preservation_profile="v1":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_stop_failed.py" --source-root {{quote(source_root)}} --container-id {{quote(container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}}{{if terminal_only == "true" { " --terminal-only" } else if terminal_only == "false" { "" } else { error("terminal_only must be true or false") } }}{{if preservation_profile == "v1" { "" } else if preservation_profile == "retained-scientific-preservation.v2" { " --preservation-profile retained-scientific-preservation.v2" } else { error("unknown preservation profile") } }}

# Preserve the exact old backend writable layer in the group's control volume.
docker-dev-succeeded-namespace-layer source_root image_id request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --layer-snapshot

# Retire one kernel-fenced old namespace after the qualified candidate's native preflight.
docker-dev-succeeded-namespace-retire source_root image_id request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --retire

# Prepare a pinned succeeded-worker recovery snapshot without stopping or running work.
docker-dev-succeeded-namespace-snapshot source_root image_id seed seed_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(seed)}} --request-sha256 {{quote(seed_sha256)}} --snapshot

# Abandon a diagnostic-only guest before an explicitly pinned fresh-state archive.
docker-dev-abandon-diagnostic source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_guest_abandon.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Observe the exact already removed namespace and finalize only its original helper.
docker-dev-succeeded-namespace-finish-failed-recreate source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --finish-failed-recreate{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

docker-dev-succeeded-namespace-finish-retirement source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --finish-retirement{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Finish only the exact partially completed stop through its retained original helper.
docker-dev-succeeded-namespace-finish-stop source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --finish-stop{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Managed succeeded namespace recreate; never invokes Solve.
docker-dev-succeeded-namespace-recreate source_root image_id request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --recreate

# Managed succeeded namespace native; never invokes Solve.
docker-dev-succeeded-namespace-native source_root image_id request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --native

# Managed succeeded namespace resume; never invokes Solve.
docker-dev-succeeded-namespace-resume source_root image_id request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --resume

# Preview/apply only the separately pinned succeeded-worker native-process stop.
docker-dev-succeeded-namespace-stop source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_succeeded_namespace_recovery.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Explicit preview by default; --apply requires the reviewed plan SHA and resume additionally its intent SHA.
docker-dev-stop-prepared-unclaimed source_root container_id image_id process_receipt_sha256 activation_attempt target target_sha256 apply="false" expected_plan_sha256="" continue_intent_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_stop_failed.py" --failure-variant prepared-unclaimed-v1 --source-root {{quote(source_root)}} --container-id {{quote(container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --activation-attempt {{quote(activation_attempt)}} --prepared-target {{quote(target)}} --prepared-target-sha256 {{quote(target_sha256)}}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires reviewed plan") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if (expected_plan_sha256 + continue_intent_sha256) == "" { "" } else { error("preview has no apply/continuation pins") } } else { error("apply must be true or false") } }}{{if continue_intent_sha256 == "" { "" } else if apply == "true" { " --continue-intent-sha256 " + quote(continue_intent_sha256) } else { error("continuation requires apply and reviewed plan") } }}

# Invoke the native WorkerNoSpawn operator in the exact diagnostic backend.
# Preview is read-only; apply preserves all run data and never repeats Solve.
docker-dev-cancel-failed-no-spawn source_root container_id image_id process_receipt_sha256 request request_sha256 apply="false" reconcile_attempt="" failed_receipt_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_no_spawn_cancellation.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}{{if reconcile_attempt == "" { if failed_receipt_sha256 == "" { "" } else { error("both loader reconciliation pins are required") } } else { if failed_receipt_sha256 == "" { error("both loader reconciliation pins are required") } else { " --reconcile-loader-failure " + quote(reconcile_attempt) + " --failed-receipt-sha256 " + quote(failed_receipt_sha256) } } }}

# Same native operator with its request read from the selected control volume.
docker-dev-cancel-failed-no-spawn-control source_root container_id image_id process_receipt_sha256 request_relative request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_no_spawn_cancellation.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --control-request-relative-path {{quote(request_relative)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Release one unknown activation whose recorded HTTP 500 precedes any API mutation,
# after the backend stopped gracefully with an empty accepted-run store. Never retries the script.
docker-dev-release-unknown-activation source_root activation:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_release_unknown_activation.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --activation {{quote(activation)}}

# Reconcile only the known pre-admission helper-output failure, preserving terminal history.
# Preview is read-only; apply requires its unchanged digest and authenticates drain.
docker-dev-reconcile-helper-output source_root activation apply="false" plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_reconcile_helper_output_failure.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --activation {{quote(activation)}}{{if apply == "true" { " --apply --plan-sha256 " + quote(plan_sha256) } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Stop one rejected startup before any RunIntent or host reservation was admitted.
# Every identity and proof is explicit; the helper never retries the script or clears state.
docker-dev-stop-unadmitted attempt config_sha256 source_root backend_container_id frontend_container_id image_id failure_marker_sha256 process_receipt_sha256 source_sha256 request_id session_id:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" stop-unadmitted --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --frontend-container-id {{quote(frontend_container_id)}} --image-id {{quote(image_id)}} --failure-marker-sha256 {{quote(failure_marker_sha256)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --source-sha256 {{quote(source_sha256)}} --request-id {{quote(request_id)}} --session-id {{quote(session_id)}}

# Interpreted launcher/cache regressions run inside the selected fixed backend.
docker-dev-control-checks source_root scope="all" oracle_wheel="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_checks.py" --source-root {{quote(source_root)}} --scope {{quote(scope)}}{{if oracle_wheel == "" { "" } else { " --oracle-wheel " + quote(oracle_wheel) } }}

# Run one closed MCP verification case (P00-P20) in the selected DEV group.
docker-dev-mcp-check source_root case_id:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" mcp-check --source-root {{quote(source_root)}} --case {{quote(case_id)}}

# Preview an observer.v1 MCP grant binding for one live session in the selected DEV group.
# Set encoding="b64" to pass unpadded base64url UTF-8 for arbitrary opaque session IDs.
mcp-grant-preview source_root session_id principal_id="" ttl_seconds="" permissions="" encoding="plain":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" mcp-grant-preview --source-root {{quote(source_root)}} {{if encoding == "plain" { "--session-id " + quote(session_id) } else if encoding == "b64" { "--session-id-b64 " + quote(session_id) } else { error("encoding must be plain or b64") } }}{{if principal_id == "" { "" } else { " --principal-id " + quote(principal_id) } }}{{if ttl_seconds == "" { "" } else { " --ttl-seconds " + quote(ttl_seconds) } }}{{if permissions == "" { "" } else { " --permissions " + quote(permissions) } }}

# Issue a scoped observer.v1 MCP grant and write its one-shot bearer token to a 0600 file.
# Set encoding="b64" to pass unpadded base64url UTF-8 for session_id and both epoch arguments.
mcp-grant-issue source_root session_id principal_id expected_api_instance_id expected_session_epoch expected_request_scope_epoch token_out_file preview_id="" ttl_seconds="" permissions="" encoding="plain":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" mcp-grant-issue --source-root {{quote(source_root)}} {{if encoding == "plain" { "--session-id " + quote(session_id) } else if encoding == "b64" { "--session-id-b64 " + quote(session_id) } else { error("encoding must be plain or b64") } }} --principal-id {{quote(principal_id)}} --expected-api-instance-id {{quote(expected_api_instance_id)}} {{if encoding == "plain" { "--expected-session-epoch " + quote(expected_session_epoch) + " --expected-request-scope-epoch " + quote(expected_request_scope_epoch) } else if encoding == "b64" { "--expected-session-epoch-b64 " + quote(expected_session_epoch) + " --expected-request-scope-epoch-b64 " + quote(expected_request_scope_epoch) } else { error("encoding must be plain or b64") } }} --token-out-file {{quote(token_out_file)}}{{if preview_id == "" { "" } else { " --preview-id " + quote(preview_id) } }}{{if ttl_seconds == "" { "" } else { " --ttl-seconds " + quote(ttl_seconds) } }}{{if permissions == "" { "" } else { " --permissions " + quote(permissions) } }}

# List active observer.v1 MCP grant metadata (never secrets) in the selected DEV group.
mcp-grant-list source_root:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" mcp-grant-list --source-root {{quote(source_root)}}

# Revoke one observer.v1 MCP grant or all grants in the selected DEV group.
mcp-grant-revoke source_root grant_id="" all="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" mcp-grant-revoke --source-root {{quote(source_root)}}{{if all == "true" { if grant_id == "" { " --all" } else { error("specify either grant_id or all=true, not both") } } else if all == "false" { if grant_id == "" { error("grant_id is required when all=false") } else { " --grant-id " + quote(grant_id) } } else { error("all must be true or false") } }}

# Preserve one qualified terminal activation outside the bounded live pool.
docker-dev-archive-activation source_root activation apply="false" plan_sha256="" rejected_no_run="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_activation_history.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --activation {{quote(activation)}}{{if rejected_no_run == "true" { " --rejected-no-run" } else if rejected_no_run == "false" { "" } else { error("rejected_no_run must be true or false") } }}{{if apply == "true" { if plan_sha256 == "" { error("apply requires a reviewed plan digest") } else { " --apply --plan-sha256 " + quote(plan_sha256) } } else if apply == "false" { if plan_sha256 == "" { "" } else { error("preview has no apply pin") } } else { error("apply must be true or false") } }}

# Run one interpreted module in the selected stopped group's managed helper.
docker-dev-offline-check source_root module:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_checks.py" --source-root {{quote(source_root)}} --offline --modules {{quote(module)}}

# Build a repair candidate in the existing Failed backend; never restart or promote it.
docker-dev-recovery-build source_root backend_container_id image_id process_receipt_sha256 owner_sha256 superseded_candidate_basename="" superseded_marker_sha256="" superseded_receipt_sha256="" superseded_make_attempt_sha256="" resume_attempt="" resume_terminal_sha256="" diagnostic_api_only="false" claimed_build_pin="" claimed_build_pin_sha256="" succeeded_worker_proof="" succeeded_worker_proof_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_recovery_build.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --owner-sha256 {{quote(owner_sha256)}}{{if (superseded_candidate_basename + superseded_marker_sha256 + superseded_receipt_sha256 + superseded_make_attempt_sha256) == "" { "" } else { " --superseded-candidate-basename " + quote(superseded_candidate_basename) + " --superseded-marker-sha256 " + quote(superseded_marker_sha256) + " --superseded-receipt-sha256 " + quote(superseded_receipt_sha256) + " --superseded-make-attempt-sha256 " + quote(superseded_make_attempt_sha256) } }}{{if (resume_attempt + resume_terminal_sha256) == "" { "" } else if resume_attempt == "" { error("resume authority requires both pins") } else if resume_terminal_sha256 == "" { error("resume authority requires both pins") } else { " --resume-attempt " + quote(resume_attempt) + " --resume-terminal-sha256 " + quote(resume_terminal_sha256) } }}{{if diagnostic_api_only == "true" { " --diagnostic-api-only" } else if diagnostic_api_only == "false" { "" } else { error("diagnostic_api_only must be true or false") } }}{{if (claimed_build_pin + claimed_build_pin_sha256) == "" { "" } else if claimed_build_pin == "" { error("claimed build requires both pin arguments") } else if claimed_build_pin_sha256 == "" { error("claimed build requires both pin arguments") } else { " --claimed-build-pin " + quote(claimed_build_pin) + " --claimed-build-pin-sha256 " + quote(claimed_build_pin_sha256) } }}{{if (claimed_build_pin + claimed_build_pin_sha256) == "" { "" } else if (succeeded_worker_proof + succeeded_worker_proof_sha256) == "" { "" } else { error("claimed and succeeded build authorities cannot be combined") } }}{{if (succeeded_worker_proof + succeeded_worker_proof_sha256) == "" { "" } else if succeeded_worker_proof == "" { error("succeeded proof requires both pins") } else if succeeded_worker_proof_sha256 == "" { error("succeeded proof requires both pins") } else { " --succeeded-worker-proof " + quote(succeeded_worker_proof) + " --succeeded-worker-proof-sha256 " + quote(succeeded_worker_proof_sha256) } }}

# Inspect one ready candidate through a private canonical package/provenance view.
docker-dev-candidate-history source_root backend_container_id image_id build_attempt candidate_receipt_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_candidate_history.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --build-attempt {{quote(build_attempt)}} --candidate-receipt-sha256 {{quote(candidate_receipt_sha256)}}

# Preview or explicitly finalize one retained own failed repair-build; no solver lease release.
docker-dev-recover-failed-build source_root backend_container_id image_id attempt request="" request_sha256="" apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_failed_build_recovery.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --attempt {{quote(attempt)}}{{if (request + request_sha256) == "" { "" } else { " --request " + quote(request) + " --request-sha256 " + quote(request_sha256) } }}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Promote one verified repair candidate without starting any runtime process.
docker-dev-promote-recovery source_root backend_container_id image_id process_receipt_sha256 owner_sha256 candidate_basename candidate_receipt_sha256 current_receipt_sha256 provenance_sha256 resume_attempt="" resume_terminal_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_recovery_build.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}} --owner-sha256 {{quote(owner_sha256)}} --promote --candidate-basename {{quote(candidate_basename)}} --candidate-receipt-sha256 {{quote(candidate_receipt_sha256)}} --current-receipt-sha256 {{quote(current_receipt_sha256)}} --provenance-sha256 {{quote(provenance_sha256)}}{{if (resume_attempt + resume_terminal_sha256) == "" { "" } else if resume_attempt == "" { error("resume authority requires both pins") } else if resume_terminal_sha256 == "" { error("resume authority requires both pins") } else { " --resume-attempt " + quote(resume_attempt) + " --resume-terminal-sha256 " + quote(resume_terminal_sha256) } }}

# Preserve one pinned unpublished package in its group's recovery archive.
docker-dev-recover-package source_root backend_container_id image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_candidate_recovery.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Probe the already-running volume DEV frontend with an image-owned browser.
# Reuse the exact pinned image or acquire it through this Compose group's
# BuildControl operation; no browser install or source/build/cache write happens
# on the host.
docker-dev-browser-qa source_root="" port="" browser_image="" timeout="180" pull_timeout="1800" saved_playback_item_id="" study_stage_rerun="" resume_fdm_grid_attempt="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_browser_qa.py" --repo-root "{{repo_root}}" {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }} {{if port == "" { "" } else { "--port " + quote(port) } }} --timeout {{quote(timeout)}} --pull-timeout {{quote(pull_timeout)}} {{if browser_image == "" { "" } else { "--browser-image " + quote(browser_image) } }} {{if saved_playback_item_id == "" { "" } else { "--saved-playback-item-id " + quote(saved_playback_item_id) } }}{{if study_stage_rerun == "" { "" } else if study_stage_rerun == "stage-b" { " --study-stage-rerun stage-b" } else if study_stage_rerun == "study" { " --study-stage-rerun study" } else if study_stage_rerun == "material-stage-a" { " --study-stage-rerun material-stage-a" } else if study_stage_rerun == "fdm-cell-study" { " --study-stage-rerun fdm-cell-study" } else if study_stage_rerun == "texture-stage-b" { " --study-stage-rerun texture-stage-b" } else if study_stage_rerun == "texture-study" { " --study-stage-rerun texture-study" } else { error("study_stage_rerun must be empty or one of the six fixed profiles") } }}{{if resume_fdm_grid_attempt == "" { "" } else if study_stage_rerun != "" { error("resume_fdm_grid_attempt cannot be combined with study_stage_rerun") } else { " --resume-fdm-grid-attempt " + quote(resume_fdm_grid_attempt) } }}

# Resume observation of one retained volume DEV start without restarting backend.
docker-dev-resume attempt config_sha256 source_root port="3197" restart_backend="false" prestart_reconciliation="" prestart_reconciliation_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" resume-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} {{if restart_backend == "true" { "--restart-backend" } else if restart_backend == "false" { "" } else { error("restart_backend must be true or false") } }}{{if prestart_reconciliation == "" { if prestart_reconciliation_sha256 == "" { "" } else { error("prestart recovery requires both pins") } } else if prestart_reconciliation_sha256 == "" { error("prestart recovery requires both pins") } else { " --prestart-reconciliation " + quote(prestart_reconciliation) + " --prestart-reconciliation-sha256 " + quote(prestart_reconciliation_sha256) } }}

# Build only in the fixed backend; its closed storage gate prevents API/native startup.
docker-dev-build-for-recovery attempt config_sha256 source_root request request_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" resume-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --restart-backend --build-for-recovery {{quote(request)}} --build-for-recovery-sha256 {{quote(request_sha256)}}

# Reconcile only the existing unknown iteration; no backend/frontend lifecycle.
docker-dev-reconcile-iteration request request_sha256 source_root port="3197" preview="false" preview_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_reconcile.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}}{{if preview == "true" { " --preview" } else if preview == "false" { "" } else { error("preview must be true or false") } }}{{if preview_sha256 == "" { "" } else { " --preview-sha256 " + quote(preview_sha256) } }}

# Preview or release one orphan control lease without starting either service.
docker-dev-reconcile-offline attempt config_sha256 source_root operation_attempt port="3197" stopped_ready_owner="false" apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" reconcile-offline-volume --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --operation-attempt {{quote(operation_attempt)}} --port {{quote(port)}}{{if stopped_ready_owner == "true" { " --stopped-ready-owner" } else if stopped_ready_owner == "false" { "" } else { error("stopped_ready_owner must be true or false") } }}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires expected_plan_sha256") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("preview cannot include expected_plan_sha256") } } else { error("apply must be true or false") } }}

# Record an interrupted idle restart after readiness or an authenticated, withheld stop.
docker-dev-reconcile-interrupted-idle attempt receipt_sha256 apply="false" expected_plan_sha256="" stopped_drain_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_idle_restart_interrupted.py" --source-root {{quote(repo_root)}} --attempt {{quote(attempt)}} --receipt-sha256 {{quote(receipt_sha256)}}{{if stopped_drain_sha256 == "" { "" } else { " --stopped-drain-sha256 " + quote(stopped_drain_sha256) } }}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires the exact preview plan digest") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("a plan digest requires apply=true") } } else { error("apply must be true or false") } }}

# Close only an orphaned pre-owner source-verification lease; preserve every log and verified receipt.
docker-dev-reconcile-interrupted-verification source_root attempt receipt_sha256 active_sha256 development_attempt development_terminal_sha256 compose_sha256 engine_id boot_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_verification_interrupted.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --receipt-sha256 {{quote(receipt_sha256)}} --active-sha256 {{quote(active_sha256)}} --development-attempt {{quote(development_attempt)}} --development-terminal-sha256 {{quote(development_terminal_sha256)}} --compose-sha256 {{quote(compose_sha256)}} --engine-id {{quote(engine_id)}} --boot-id {{quote(boot_id)}}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires the exact preview plan digest") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("a plan digest requires apply=true") } } else { error("apply must be true or false") } }}

# Preview or confirm a timed-out MicroLab verification with the original helper still running.
docker-dev-reconcile-timed-out-verification source_root attempt receipt_sha256 helper_id backend_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_verification_interrupted.py" --timed-out-microlab --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --receipt-sha256 {{quote(receipt_sha256)}} --helper-id {{quote(helper_id)}} --backend-id {{quote(backend_id)}}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires the exact preview plan digest") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("a plan digest requires apply=true") } } else { error("apply must be true or false") } }}

# Reconcile an interrupted MicroLab check with a pinned host observer and a live owner.
docker-dev-reconcile-interrupted-observer source_root attempt receipt_sha256 helper_id backend_id apply="false" expected_plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_verification_interrupted.py" --interrupted-microlab --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --receipt-sha256 {{quote(receipt_sha256)}} --helper-id {{quote(helper_id)}} --backend-id {{quote(backend_id)}}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires the exact preview plan digest") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("a plan digest requires apply=true") } } else { error("apply must be true or false") } }}

# Confirm one interrupted development only; preview never changes its native receipt.
docker-dev-reconcile-development request request_sha256 source_root apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_development_interrupted.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Failure-only recovery for an initial Compose rejection before either service exists.
docker-dev-reconcile-network-failure source_root attempt receipt_sha256 compose_sha256 engine_id apply="false" recover_absent_helper="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_network_failure_reconcile.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --receipt-sha256 {{quote(receipt_sha256)}} --compose-sha256 {{quote(compose_sha256)}} --engine-id {{quote(engine_id)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}{{if recover_absent_helper == "true" { " --recover-absent-helper" } else if recover_absent_helper == "false" { "" } else { error("recover_absent_helper must be true or false") } }}

# Confirm only the pinned pre-daemon resume refusal; preview is read-only.
docker-dev-reconcile-resume-preflight request request_sha256 source_root apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_resume_preflight_recovery.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Confirm one exact post-reboot resume failure; never start services or change native ownership.
docker-dev-reconcile-resume request request_sha256 source_root apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_development_interrupted.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Prepare device evidence after WSL reboot; no runtime admission, start or Solve.
docker-dev-readmit-linux-storage request request_sha256 source_root image_id apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_linux_native_readmission.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}} --image-id {{quote(image_id)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Confirm one canceled BuildKit toolchain only; preserve images, caches and verified receipt.
docker-dev-reconcile-toolchain request request_sha256 source_root preview="true":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_toolchain_reconcile.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}}{{if preview == "true" { " --preview" } else if preview == "false" { "" } else { error("preview must be true or false") } }}

# Preview or release one stale control lease whose helper and service pair no longer exist.
docker-dev-reconcile-orphaned-lease source_root attempt apply="false" expected_plan_sha256="" helper_image="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_orphaned_lease.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}}{{if helper_image == "" { "" } else { " --helper-image " + quote(helper_image) } }}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires the exact preview plan digest") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("a plan digest requires apply=true") } } else { error("apply must be true or false") } }}

# Validate or reconcile one exact completed output-preflight HTTP rejection; never retry Solve.
docker-dev-reconcile-activation request request_sha256 source_root port="3197" preview="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_reconcile.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}}{{if preview == "true" { " --preview" } else if preview == "false" { "" } else { error("preview must be true or false") } }}

# Activate one script in the exact currently running group. The control-volume
# verified receipts supply attempt/configuration pins; ambiguity fails closed.
docker-dev-script script source_root="" port="" request_id="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" script --script {{quote(script)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }} {{if port == "" { "" } else { "--port " + quote(port) } }} {{if request_id == "" { "" } else { "--request-id " + quote(request_id) } }}

# Execute one batch MPI script via mpirun inside the selected group's running backend container.
docker-dev-mpi-script np script source_root="" port="" output_group="" nonlinear_cuda_trace="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_mpi.py" --repo-root "{{repo_root}}" --np {{quote(np)}} --script {{quote(script)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }} {{if port == "" { "" } else { "--port " + quote(port) } }} {{if output_group == "" { "" } else { "--output-group " + quote(output_group) + " --bind-to 'none'" } }} {{if nonlinear_cuda_trace == "true" { "--nonlinear-cuda-trace" } else if nonlinear_cuda_trace == "false" { "" } else { error("nonlinear_cuda_trace must be true or false") } }}

# Run in the foreground with live progress and exact-run Ctrl+C cancellation.
# Explicit attempt/config/source pins are verified before activation.
docker-dev-script-pinned attempt config_sha256 source_root script request_id="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" run-script --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --script {{quote(script)}} {{if request_id == "" { "" } else { "--request-id " + quote(request_id) } }}

# Submit a prepared accepted request once in the pinned current backend.
# A durable per-run fence forbids replay after a lost HTTP response.
docker-dev-submit-accepted attempt config_sha256 source_root source_snapshot_sha256 request_relative request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_submit_accepted.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-snapshot-sha256 {{quote(source_snapshot_sha256)}} --request-relative {{quote(request_relative)}} --request-sha256 {{quote(request_sha256)}}

# Reconcile an accepted run and materialize only its missing task catalog.
docker-dev-materialize-accepted attempt config_sha256 source_root source_snapshot_sha256 request_relative request_sha256 payload_fingerprint:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_submit_accepted.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-snapshot-sha256 {{quote(source_snapshot_sha256)}} --request-relative {{quote(request_relative)}} --request-sha256 {{quote(request_sha256)}} --operation 'materialize' --payload-fingerprint {{quote(payload_fingerprint)}}

# Restart a pinned healthy backend only when its API confirms no active session.
# Replace only the frontend generation; backend/source correspondence is required.
docker-dev-refresh-frontend attempt config_sha256 source_root port="3197" frozen_resume="" frozen_resume_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" refresh-frontend-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} {{if frozen_resume == "" { if frozen_resume_sha256 == "" { "" } else { error("frozen frontend recovery requires both pins") } } else if frozen_resume_sha256 == "" { error("frozen frontend recovery requires both pins") } else { "--frontend-frozen-resume " + quote(frozen_resume) + " --frontend-frozen-resume-sha256 " + quote(frozen_resume_sha256) } }}

# Prepare one exact retained frontend completion; no service mutation or Solve.
docker-dev-prepare-frontend-completion attempt base_attempt source_root port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_frontend_refresh_reconcile.py" --prepare --attempt {{quote(attempt)}} --base-attempt {{quote(base_attempt)}} --source-root {{quote(source_root)}} --port {{quote(port)}}

# Complete only the reviewed control-volume request; never repeat recreation.
docker-dev-complete-frontend-refresh request request_sha256 source_root:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_frontend_refresh_reconcile.py" --apply --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}} --source-root {{quote(source_root)}}

docker-dev-restart-idle attempt config_sha256 source_root port="3197" allow_prepared_session="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}}{{if allow_prepared_session == "true" { " --allow-prepared-session" } else if allow_prepared_session == "false" { "" } else { error("allow_prepared_session must be true or false") } }}

# Read-only pins for a pre-owner startup-fenced API; never stop or recover it.
docker-dev-inspect-startup-diagnostic source_root backend_container_id image_id report:
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_startup_diagnostic.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --report {{quote(report)}}

# Preview/apply a pinned pre-owner startup-diagnostic stop; never replay a script.
docker-dev-stop-startup-diagnostic source_root image_id request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_stop_startup_diagnostic.py" --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Inspect or stop the exact fenced diagnostic API; preserve Unknown and all data.
docker-dev-stop-diagnostic attempt config_sha256 source_root port="3197" resume_attempt="" preview="true":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" stop-diagnostic-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}}{{if resume_attempt == "" { "" } else { " --resume-attempt " + quote(resume_attempt) } }}{{if preview == "true" { " --preview" } else if preview == "false" { "" } else { error("preview must be true or false") } }}

# Preview/apply one drained-group candidate bootstrap without promoting or serving it.
docker-dev-ledger-bootstrap attempt config_sha256 source_root image_id port="3203" apply="false" allow_prepared_session="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_group_ledger_bootstrap_host.py" --repo-root "{{repo_root}}" --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --image-id {{quote(image_id)}} --port {{quote(port)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}{{if allow_prepared_session == "true" { " --allow-prepared-session" } else if allow_prepared_session == "false" { "" } else { error("allow_prepared_session must be true or false") } }}

# Inspect or transfer a pinned stopped group's native-validated ledger.
docker-dev-ledger-relocate bootstrap_attempt bootstrap_sha256 source_root image_id mode="inspect" request="" request_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_group_ledger_relocation_host.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --bootstrap-attempt {{quote(bootstrap_attempt)}} --bootstrap-sha256 {{quote(bootstrap_sha256)}} --image-id {{quote(image_id)}} --mode {{if mode == "inspect" { quote(mode) } else if mode == "transfer" { quote(mode) } else { error("mode must be inspect or transfer") } }}{{if request == "" { if request_sha256 == "" { "" } else { error("request requires both pins") } } else if request_sha256 == "" { error("request requires both pins") } else { " --request " + quote(request) + " --request-sha256 " + quote(request_sha256) } }}

# Publish the verified relocated candidate; API/runtime remain stopped.
docker-dev-ledger-promote bootstrap_attempt bootstrap_sha256 source_root image_id relocation_receipt relocation_receipt_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_group_ledger_promote_host.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --bootstrap-attempt {{quote(bootstrap_attempt)}} --bootstrap-sha256 {{quote(bootstrap_sha256)}} --image-id {{quote(image_id)}} --relocation-receipt {{quote(relocation_receipt)}} --relocation-receipt-sha256 {{quote(relocation_receipt_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Finish the verified group migration and reuse the canonical retained storage start.
docker-dev-ledger-finish promotion_attempt promotion_sha256 source_root image_id apply="false" completed_finish="" completed_finish_sha256="" failed_development="" failed_development_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_group_ledger_finish_host.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --promotion-attempt {{quote(promotion_attempt)}} --promotion-sha256 {{quote(promotion_sha256)}} --image-id {{quote(image_id)}} --completed-finish {{quote(completed_finish)}} --completed-finish-sha256 {{quote(completed_finish_sha256)}} --failed-development {{quote(failed_development)}} --failed-development-sha256 {{quote(failed_development_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Preview or TERM-drain one Ready API SIGABRT; apply requires the exact reviewed plan.
docker-dev-stop-api-exit attempt config_sha256 source_root backend_container_id frontend_container_id image_id process_receipt_sha256 port="3197" apply="false" plan_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_volume_api_exit_stop.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --port {{quote(port)}} --backend-container-id {{quote(backend_container_id)}} --frontend-container-id {{quote(frontend_container_id)}} --image-id {{quote(image_id)}} --process-receipt-sha256 {{quote(process_receipt_sha256)}}{{if apply == "true" { if plan_sha256 == "" { error("apply requires the reviewed plan SHA-256") } else { " --apply --plan-sha256 " + quote(plan_sha256) } } else if apply == "false" { if plan_sha256 == "" { " --preview" } else { error("preview does not accept a plan SHA-256") } } else { error("apply must be true or false") } }}

# Drain an idle backend without starting it again; retain all data and cache.
docker-dev-stop-idle attempt config_sha256 source_root port="3197" allow_prepared_session="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --stop-only{{if allow_prepared_session == "true" { " --allow-prepared-session" } else if allow_prepared_session == "false" { "" } else { error("allow_prepared_session must be true or false") } }}

# Drain a terminal session and pin its native evidence for a retained restore.
docker-dev-capture-terminal attempt config_sha256 source_root port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --stop-only --allow-prepared-session --capture-terminal-observation

# Stop one exact released prelaunch-failed Study only after API quiescence proof.
docker-dev-stop-prelaunch-failure attempt config_sha256 source_root port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --stop-only --quiesce-api --capture-prelaunch-failure

# Preserve a stale public Running run only after exact native terminal inspection.
docker-dev-stop-native-terminal attempt config_sha256 source_root port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --stop-only --quiesce-api --capture-native-terminal

# Archive the exact preserved namespace before building a fresh development runtime.
docker-dev-recreate-native-terminal attempt config_sha256 source_root stop_attempt stop_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --fresh-state --native-terminal-stop {{quote(stop_attempt)}} --native-terminal-stop-sha256 {{quote(stop_sha256)}}

# Recreate the pinned group and restore the exact capture from the stop receipt.
docker-dev-continue-terminal attempt config_sha256 source_root recreation_attempt recreation_sha256 failed_start_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --completed-recreation-attempt {{quote(recreation_attempt)}} --completed-recreation-sha256 {{quote(recreation_sha256)}} --failed-terminal-start-sha256 {{quote(failed_start_sha256)}}

docker-dev-restore-terminal attempt config_sha256 source_root stop_attempt port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --terminal-observation-stop {{quote(stop_attempt)}}

# Archive only the exact released prelaunch-failure stop into fresh state.
docker-dev-recreate-prelaunch-failure attempt config_sha256 source_root stop_attempt stop_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --fresh-state --prelaunch-failure-stop {{quote(stop_attempt)}} --prelaunch-failure-stop-sha256 {{quote(stop_sha256)}}

# Restart only the explicitly saved, pinned, unadmitted authoring session.
docker-dev-restart-saved-authoring attempt config_sha256 source_root checkpoint checkpoint_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --saved-authoring-checkpoint {{quote(checkpoint)}} --saved-authoring-checkpoint-sha256 {{quote(checkpoint_sha256)}}

# Replace exact retained volume DEV services, preserving caches and Windows state.
# Explicit v6 successor authority; the launcher validates the published binding again under its lease.
docker-dev-recreate-pending-recovery attempt config_sha256 source_root successor successor_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --pending-recovery-successor {{quote(successor)}} --pending-recovery-successor-sha256 {{quote(successor_sha256)}}
docker-dev-recreate-volume attempt config_sha256 source_root port="3197" fresh_state="false" recovery_authorization="" completed_recreation_attempt="" completed_recreation_sha256="" drained_successor_proof="" drained_successor_proof_sha256="" terminal_observation_proof="" terminal_observation_proof_sha256="" prepared_quarantine_sha256="" abandoned_diagnostic_proof="" abandoned_diagnostic_proof_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}}{{if recovery_authorization == "" { "" } else { " --recovery-authorization " + quote(recovery_authorization) } }}{{if fresh_state == "true" { " --fresh-state" } else if fresh_state == "false" { "" } else { error("fresh_state must be true or false") } }}{{if completed_recreation_attempt == "" { if completed_recreation_sha256 == "" { "" } else { error("completed recreation requires both attempt and SHA-256") } } else if completed_recreation_sha256 == "" { error("completed recreation requires both attempt and SHA-256") } else { " --completed-recreation-attempt " + quote(completed_recreation_attempt) + " --completed-recreation-sha256 " + quote(completed_recreation_sha256) } }}{{if drained_successor_proof == "" { if drained_successor_proof_sha256 == "" { "" } else { error("drained successor requires both proof and SHA-256") } } else if drained_successor_proof_sha256 == "" { error("drained successor requires both proof and SHA-256") } else { " --drained-successor-proof " + quote(drained_successor_proof) + " --drained-successor-proof-sha256 " + quote(drained_successor_proof_sha256) } }}{{if terminal_observation_proof == "" { if terminal_observation_proof_sha256 == "" { "" } else { error("terminal observation requires both proof and SHA-256") } } else if terminal_observation_proof_sha256 == "" { error("terminal observation requires both proof and SHA-256") } else { " --terminal-observation-proof " + quote(terminal_observation_proof) + " --terminal-observation-proof-sha256 " + quote(terminal_observation_proof_sha256) } }}{{if prepared_quarantine_sha256 == "" { "" } else if fresh_state == "true" { " --prepared-quarantine-sha256 " + quote(prepared_quarantine_sha256) } else { error("prepared quarantine requires fresh_state=true") } }}{{if prepared_quarantine_sha256 == "" { "" } else if (abandoned_diagnostic_proof + abandoned_diagnostic_proof_sha256) == "" { "" } else { error("prepared quarantine and abandoned diagnostic authorities cannot be combined") } }}{{if abandoned_diagnostic_proof == "" { if abandoned_diagnostic_proof_sha256 == "" { "" } else { error("abandoned diagnostic requires both proof and SHA-256") } } else if abandoned_diagnostic_proof_sha256 == "" { error("abandoned diagnostic requires both proof and SHA-256") } else { " --abandoned-diagnostic-proof " + quote(abandoned_diagnostic_proof) + " --abandoned-diagnostic-proof-sha256 " + quote(abandoned_diagnostic_proof_sha256) } }}

# Archive the exact failed master incarnation after verified Linux host-state loss.
docker-dev-recreate-lost-state attempt config_sha256 source_root stop_pin port:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --fresh-state --lost-state-stop {{quote(stop_pin)}}

# Continue one exact completed recreation without repeating service removal.
docker-dev-resume-recreation attempt config_sha256 source_root recreation_attempt port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --resume-recreation {{quote(recreation_attempt)}}

# Continue one exact failed-before-archive fresh recreation. Preview by default;
# apply requires the exact plan SHA printed by the preview.
docker-dev-resume-interrupted-fresh-archive prior_attempt config_sha256 source_root recreation_attempt unknown_receipt_sha256 helper_container_id helper_image engine_id expected_plan_sha256="" apply="false" prepared_quarantine_sha256="" prepared_archive_terminal_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" resume-interrupted-fresh-archive --prior-attempt {{quote(prior_attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --recreation-attempt {{quote(recreation_attempt)}} --unknown-receipt-sha256 {{quote(unknown_receipt_sha256)}} --helper-container-id {{quote(helper_container_id)}} --helper-image {{quote(helper_image)}} --engine-id {{quote(engine_id)}}{{if (prepared_quarantine_sha256 + prepared_archive_terminal_sha256) == "" { "" } else if prepared_quarantine_sha256 == "" { error("prepared archive requires paired quarantine and archive terminal digests") } else if prepared_archive_terminal_sha256 == "" { error("prepared archive requires paired quarantine and archive terminal digests") } else { " --prepared-quarantine-sha256 " + quote(prepared_quarantine_sha256) + " --prepared-archive-terminal-sha256 " + quote(prepared_archive_terminal_sha256) } }}{{if apply == "true" { if expected_plan_sha256 == "" { error("apply requires expected_plan_sha256 from preview") } else { " --apply --expected-plan-sha256 " + quote(expected_plan_sha256) } } else if apply == "false" { if expected_plan_sha256 == "" { "" } else { error("expected_plan_sha256 requires apply=true") } } else { error("apply must be true or false") } }}

# Drain saved authoring before a managed configuration migration; preserve all data.
docker-dev-stop-saved-authoring attempt config_sha256 source_root checkpoint checkpoint_sha256 port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" restart-idle-volume --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --saved-authoring-checkpoint {{quote(checkpoint)}} --saved-authoring-checkpoint-sha256 {{quote(checkpoint_sha256)}} --stop-only

# Read-only preview by default; apply creates a verified copy for one stopped master.
docker-dev-recover-isolated source_root operator_pins recovery_id terminal_runs held_runs restore_run_id apply="false" successor_snapshot="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_isolated_session_recovery.py" --repo-root "{{repo_root}}" --source-root {{quote(source_root)}} --operator-pins {{quote(operator_pins)}} --recovery-id {{quote(recovery_id)}} --retained-terminal-runs {{quote(terminal_runs)}} --retained-held-manual-runs {{quote(held_runs)}} --restore-run-id {{quote(restore_run_id)}} {{if apply == "true" { "--apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }} {{if successor_snapshot == "true" { "--successor-snapshot" } else if successor_snapshot == "false" { "" } else { error("successor_snapshot must be true or false") } }}

# Explicit managed recovery of one stopped Docker namespace. The old attempt,
# Compose config digest, source checkout, frontend port, and control-volume
# authorization are all required; no ordinary recreation fallback is allowed.
docker-dev-recover-container old_attempt config_sha256 source_root port recovery_authorization:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate-volume --attempt {{quote(old_attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --port {{quote(port)}} --recovery-authorization {{quote(recovery_authorization)}}

# Controlled recreation of one terminal failed direct-development run.  The
# receipt and config digest are mandatory; this is not unknown-owner recovery.
docker-dev-recreate run_receipt previous_config_sha256 source_root="" port="3197" gpu_access="auto":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" recreate --direct-development --run-receipt {{quote(run_receipt)}} --previous-config-sha256 {{quote(previous_config_sha256)}} --gpu-access {{quote(gpu_access)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }} --port {{quote(port)}}

# Explicit operator-only recovery of a consumed worker permit after namespace teardown.
# The pinned request never retries Solve; unknown outcome and history are retained.
docker-dev-recover-orphan pins target_container project diagnostics_root resume_before_stop="false":
    @{{storage_python}} "{{repo_root}}/scripts/recover_docker_orphan.py" --pins {{quote(pins)}} --target-container {{quote(target_container)}} --project {{quote(project)}} --diagnostics-root {{quote(diagnostics_root)}} {{if resume_before_stop == "true" { "--resume-before-stop" } else if resume_before_stop == "false" { "" } else { error("resume_before_stop must be true or false") } }}

# Compatibility start alias: starts both fixed services; use backend restart for iteration.
docker-dev-build source_root="" gpu_access="auto":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" build --gpu-access {{quote(gpu_access)}} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}

# Legacy/frozen managed-runtime and release/qualification routes below.
# They are separate from daily docker-dev and must never be its fallback.
# Submit a clean commit to the shared runner using independent source copies.
docker-all-build commit:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" submit --commit {{quote(commit)}}

# Assemble a complete offline GPU image from a verified managed release.
docker-all-image job_id commit:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" build-image --job-id {{quote(job_id)}} --commit {{quote(commit)}}

docker-all-start assembly_receipt port="3197" source_root="" startup_script="":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" start --assembly-receipt {{quote(assembly_receipt)}} --port {{quote(port)}}{{if source_root == "" { "" } else { " --source-root " + quote(source_root) } }}{{if startup_script == "" { "" } else { " --startup-script " + quote(startup_script) } }}

# Live source defaults to the Git main checkout; source_root can select a worktree.
docker-all-dev assembly_receipt port="3197" source_root="" startup_script="":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" start --assembly-receipt {{quote(assembly_receipt)}} --port {{quote(port)}} --frontend 'dev'{{if source_root == "" { "" } else { " --source-root " + quote(source_root) } }}{{if startup_script == "" { "" } else { " --startup-script " + quote(startup_script) } }}

# Explicit immutable snapshot of the selected checkout; no restart.
docker-all-dev-backend-build source_root="":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" submit-development {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}

docker-all-dev-image job_id commit source_digest="" native_snapshot_sha256="" source_root="":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_docker_runtime.py" --repo-root "{{repo_root}}" build-image --job-id {{quote(job_id)}} --commit {{quote(commit)}} --development {{if (source_digest + native_snapshot_sha256) == "" { "" } else { "--source-digest " + quote(source_digest) + " --native-snapshot-sha256 " + quote(native_snapshot_sha256) } }} {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}

# Fixed GPU execution and FMS round-trip; never build or restart a runtime.
docker-all-verify run_receipt:
    @{{storage_python}} "{{repo_root}}/scripts/verify_docker_all_runtime.py" --repo-root "{{repo_root}}" {{quote(run_receipt)}}

# Bootstrap only the pinned FEM/GPU dependency image on a fresh Windows host.
# The helper owns storage initialization, the global heavy lock, and its
# enrolled-runner admission; this route must not run generic compatibility
# preparation first.
docker-all-toolchain-bootstrap:
    @{{storage_python}} "{{justfile_directory()}}/scripts/bootstrap_docker_toolchain.py" --repo-root "{{justfile_directory()}}"

storage-inventory:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" inventory --repo-root "{{repo_root}}" --format json

# Launch an already successful managed CPU release; never build or install.
run-managed-browser job_id commit port="3104":
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_browser.py" --repo-root "{{repo_root}}" --job-id {{job_id}} --commit {{commit}} --port {{port}}

# A WIP snapshot needs both content identities as well as its base commit.
run-managed-browser-snapshot job_id commit source_digest native_snapshot_sha256 port="3104":
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_browser.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --port {{quote(port)}}

# Real workspace on a private tmpfs session; retained launch evidence, no build.
run-managed-browser-snapshot-ram job_id commit source_digest native_snapshot_sha256 port="3106":
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_browser.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --port {{quote(port)}} --ephemeral

# Approved scientific fixture only: RAM session, retained export, no build.
run-managed-antenna-ram job_id commit source_digest native_snapshot_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_ram.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}}

observe-managed-antenna-ram run_root:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_ram.py" --repo-root "{{repo_root}}" observe --run-root {{quote(run_root)}}

# Real API publication/read-back: fixed CPU fixture, loopback-only RAM session.
run-managed-antenna-http-ram job_id commit source_digest native_snapshot_sha256 fixture="magnetic" browser_port="":
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_http_ram.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --fixture {{quote(fixture)}}{{if browser_port == "" { "" } else { " --browser-inspection-port " + quote(browser_port) } }}
# Same pinned current input, but no magnetic probe physics or LLG scaffold.
run-managed-antenna-standalone-ram job_id commit source_digest native_snapshot_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_ram.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --standalone

# Explicit archive round-trip gate in the same disposable RAM ownership boundary.
run-managed-antenna-cold-http-ram job_id commit source_digest native_snapshot_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_http_ram.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --verify-cold-import

# Separate source-only API gate; also checks magnetic read-model absence after import.
run-managed-antenna-standalone-cold-http-ram job_id commit source_digest native_snapshot_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_http_ram.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --verify-cold-import --standalone

observe-managed-antenna-http-ram run_root:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_http_ram.py" --repo-root "{{repo_root}}" observe --run-root {{quote(run_root)}}

# Complete only the retained browser proof for this owned cold RAM inspection.
complete-managed-antenna-http-ram-browser run_root proof_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_antenna_http_ram.py" --repo-root "{{repo_root}}" complete-browser --run-root {{quote(run_root)}} --proof-sha256 {{quote(proof_sha256)}}

# No-build public accepted full-3D inspection from a pinned managed capsule.
verify-api-accepted-closed-loop-runtime request request_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/launch_accepted_closed_loop_runtime.py" --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}

# Fixed public FEM transport oracle from an already verified CPU package.
run-managed-transport-oracles job_id commit source_digest native_snapshot_sha256:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_transport_oracles.py" --repo-root "{{repo_root}}" start --job-id {{quote(job_id)}} --commit {{quote(commit)}} --source-digest {{quote(source_digest)}} --native-snapshot-sha256 {{quote(native_snapshot_sha256)}}

observe-managed-transport-oracles run_root:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_transport_oracles.py" --repo-root "{{repo_root}}" observe --run-root {{quote(run_root)}}

storage-prepare:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" prepare-links --repo-root "{{repo_root}}" --compat --frontend

# Diagnostic source-check worker; this is not a managed FEM qualification image.
runner-image:
    docker build --network none --pull=false -t fullmag/local-runner-source:development scripts/local_runner

runner-build-image toolchain_image tag="fullmag/local-runner-build:development" cpu_mfem="0" network="none":
    docker --context desktop-linux build --network {{quote(network)}} --pull=false --build-arg TOOLCHAIN_IMAGE={{quote(toolchain_image)}} --build-arg CPU_MFEM_ONLY={{quote(cpu_mfem)}} -f scripts/local_runner/Dockerfile.build -t {{quote(tag)}} scripts/local_runner

# Diagnostic legacy producer; use the frozen recipes for deployment evidence.
runner-coordinator-image:
    docker --context desktop-linux build --network none --pull=false -f scripts/local_runner/Dockerfile.coordinator -t fullmag/build-runner:development scripts

# Explicit network download of only the pinned coordinator base.
runner-coordinator-base:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/coordinator_image.py" provision-base --repo-root {{quote(repo_root)}}

# Freeze an explicit committed coordinator source without changing the operator.
runner-coordinator-context ref:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/coordinator_image.py" prepare-image-context --repo-root {{quote(repo_root)}} --source commit --ref {{quote(ref)}}

runner-coordinator-image-frozen context context_sha256 tag:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/coordinator_image.py" build-image --repo-root {{quote(repo_root)}} --context {{quote(context)}} --context-sha256 {{quote(context_sha256)}} --tag {{quote(tag)}}

runner-container-configure image_id:
    {{storage_python}} scripts/local_runner_cli.py container-configure --image-id {{quote(image_id)}}

runner-container-start:
    {{storage_python}} scripts/local_runner_cli.py container-start

runner-container-status:
    {{storage_python}} scripts/local_runner_cli.py container-status

runner-container-stop:
    {{storage_python}} scripts/local_runner_cli.py container-stop

runner-test:
    {{storage_python}} -m unittest discover -s scripts -p 'test_local_runner_*.py'
    {{storage_python}} -m unittest discover -s scripts -p 'test_storage_capabilities.py'
    {{storage_python}} -m unittest discover -s scripts/tests/local_runner -p 'test_*.py'

# Diagnostic only: never enrolls a storage backend for FEM qualification.
runner-storage-probe role="build":
    {{storage_python}} scripts/probe_docker_storage.py --role {{quote(role)}}

runner-storage-probe-case-sensitive:
    {{storage_python}} scripts/probe_docker_storage.py --role build --case-sensitive

runner-submit mode ref="":
    {{storage_python}} scripts/local_runner_cli.py submit --source {{quote(mode)}} {{if ref == "" { "" } else { "--ref " + quote(ref) } }}

runner-status job:
    {{storage_python}} scripts/local_runner_cli.py status {{quote(job)}}

runner-logs job:
    {{storage_python}} scripts/local_runner_cli.py logs {{quote(job)}}

runner-wait job timeout="30":
    {{storage_python}} scripts/local_runner_cli.py wait {{quote(job)}} --timeout-seconds {{quote(timeout)}}

runner-list:
    {{storage_python}} scripts/local_runner_cli.py list

runner-doctor:
    {{storage_python}} scripts/local_runner_cli.py doctor

runner-cancel job:
    {{storage_python}} scripts/local_runner_cli.py cancel {{quote(job)}}

runner-configure image_id:
    {{storage_python}} scripts/local_runner_cli.py configure-image --image-id {{quote(image_id)}}

runner-once:
    {{storage_python}} scripts/local_runner_cli.py run-once

# Build catalogue: immutable source selection, no user-supplied shell command.
runner-build mode profile="fem-cpu-release" ref="" untracked_manifest="":
    {{storage_python}} scripts/local_runner_cli.py submit --operation build --profile {{quote(profile)}} --source {{quote(mode)}} {{if ref == "" { "" } else { "--ref " + quote(ref) } }} {{if untracked_manifest == "" { "" } else { "--include-untracked-from " + quote(untracked_manifest) } }}

# Offline external-reference image provisioning; native compilation uses the queue.
runner-boris-toolchain-context bundle wheel_bundle base_image:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/boris_toolchain.py" prepare-image-context --repo-root {{quote(repo_root)}} --bundle {{quote(bundle)}} --wheel-bundle {{quote(wheel_bundle)}} --base-image {{quote(base_image)}}

runner-boris-toolchain-image context tag:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/boris_toolchain.py" build-image --repo-root {{quote(repo_root)}} --context {{quote(context)}} --tag {{quote(tag)}}

# Capture clean pinned BORIS sources under resolver-owned storage; no build.
runner-boris-image-context boris_source toolchain_image toolchain_proof toolchain_context toolchain_container:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/boris_cpu.py" prepare-image-context --repo-root {{quote(repo_root)}} --boris-source {{quote(boris_source)}} --toolchain-image {{quote(toolchain_image)}} --toolchain-proof {{quote(toolchain_proof)}} --toolchain-context {{quote(toolchain_context)}} --toolchain-container {{quote(toolchain_container)}}

# This provisions source bytes only; solver compilation uses runner-boris-build.
runner-boris-image context tag:
    @{{storage_python}} "{{repo_root}}/scripts/local_runner/boris_cpu.py" build-image --repo-root {{quote(repo_root)}} --context {{quote(context)}} --tag {{quote(tag)}}

# External CPU reference uses the same single heavy-build queue after opt-in.
runner-boris-build mode ref="":
    @{{storage_python}} "{{repo_root}}/scripts/local_runner_cli.py" submit --operation build --profile boris-cpu-v1 --source {{quote(mode)}} {{if ref == "" { "" } else { "--ref " + quote(ref) } }}

# Fixed external CPU reference run from a successful receipt; no build/install.
run-managed-boris-nf job_id resolution:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf.py" --repo-root {{quote(repo_root)}} start --job-id {{quote(job_id)}} --resolution {{quote(resolution)}}

observe-managed-boris-nf runtime_id:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf.py" --repo-root {{quote(repo_root)}} observe --runtime-id {{quote(runtime_id)}}

# Separate runtime-tools provenance; reuses an immutable successful BORIS build.
run-managed-boris-nf-v2 job_id resolution:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf_v2.py" --repo-root {{quote(repo_root)}} run --job-id {{quote(job_id)}} --resolution {{quote(resolution)}}

observe-managed-boris-nf-v2 runtime_id:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf_v2.py" --repo-root {{quote(repo_root)}} observe --runtime-id {{quote(runtime_id)}}

# New common-case inputs and runtime.v4; r1/r2 require the preceding capacity run.
run-managed-boris-nf-common-v3 job_id case_key previous_runtime_id="":
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf_v3.py" --repo-root {{quote(repo_root)}} run --job-id {{quote(job_id)}} --case {{quote(case_key)}} --previous-runtime-id {{quote(previous_runtime_id)}}

observe-managed-boris-nf-common-v3 runtime_id:
    @{{storage_python}} "{{repo_root}}/scripts/run_managed_boris_nf_v3.py" --repo-root {{quote(repo_root)}} observe --runtime-id {{quote(runtime_id)}}

# Consume one completed managed CPU/SLEPc build; this recipe never builds an
# image or native target and writes only a new run below canonical storage.
run-comsol-dispersion-benchmark job_id cases="c0,c1,a1" timeout_seconds="21600":
    {{storage_python}} "{{repo_root}}/scripts/run_comsol_dispersion_benchmark.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}} --cases {{quote(cases)}} --timeout-seconds {{quote(timeout_seconds)}}

# Numerical DE pilot; science qualification is a separate postsolve gate.
run-de-100nm-pilot job_id:
    {{storage_python}} "{{repo_root}}/scripts/run_de_100nm_pilot.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}}

# Bounded forensic startup probe; consumes only a terminal failed CPU/SLEPc job.
diagnose-managed-fem-startup job_id:
    {{storage_python}} "{{repo_root}}/scripts/diagnose_managed_fem_startup.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}}

# Frozen 10 nm DE control; sampling is k0, k2, two, five or signed-eleven.
run-de-smoke job_id sampling="two" model_ref="":
    {{storage_python}} "{{repo_root}}/scripts/run_de_100nm_pilot.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}} --pilot {{quote("de-smoke-" + sampling)}} {{if model_ref == "" { "" } else { "--model-ref " + quote(model_ref) } }}

# Closed serial/adaptive parity probe. The driver verifies the completed
# managed runtime job and source digest against the pinned input manifest.
# Build FIFO and runtime execution remain separate contracts.
run-de-smoke-parallel-probe job_id source_digest mode="serial":
    {{storage_python}} "{{repo_root}}/scripts/run_de_100nm_pilot.py" --repo-root "{{repo_root}}" --job-id {{quote(job_id)}} --probe-build-source-digest {{quote(source_digest)}} --pilot de-smoke-parallel-probe --parallel-mode {{quote(mode)}}

runner-configure-build profile image_id:
    {{storage_python}} scripts/local_runner_cli.py configure-build --profile {{quote(profile)}} --image-id {{quote(image_id)}}

runner-container-resume:
    {{storage_python}} scripts/local_runner_cli.py container-resume

runner-retention-plan:
    {{storage_python}} scripts/local_runner_cli.py retention-plan

runner-retention-preview scope="execution":
    {{storage_python}} scripts/local_runner_cli.py retention-preview --scope {{quote(scope)}}

runner-retention-get plan_id:
    {{storage_python}} scripts/local_runner_cli.py retention-get {{quote(plan_id)}}

runner-retention-apply plan_id:
    {{storage_python}} scripts/local_runner_cli.py retention-apply {{quote(plan_id)}}

runner-container-replace image_id preview_id="":
    {{storage_python}} scripts/local_runner_cli.py container-replace --image-id {{quote(image_id)}} {{if preview_id == "" { "" } else { "--abandon-readonly-preview " + quote(preview_id) } }}

runner-reconcile job:
    {{storage_python}} scripts/local_runner_cli.py reconcile {{quote(job)}}

# Explicit worktree ownership operations.  `quote()` keeps task metadata as
# one shell argument even when owner/purpose contains spaces or apostrophes.
worktree-register task_id owner purpose:
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" register --repo-root "{{repo_root}}" --task-id {{quote(task_id)}} --owner {{quote(owner)}} --purpose {{quote(purpose)}}

worktree-finish task_id owner purpose state="completed" retirement_resume="" cleanup_ephemera="true":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" finish --repo-root "{{repo_root}}" --task-id {{quote(task_id)}} --owner {{quote(owner)}} --purpose {{quote(purpose)}} --state {{quote(state)}}{{if retirement_resume == "" { "" } else { " --retirement-resume " + quote(retirement_resume) } }}{{if state == "completed" { if cleanup_ephemera == "true" { " --cleanup-ephemera" } else { "" } } else { "" } }}

worktree-cleanup-ephemera dry_run="false":
    @{{storage_python}} "{{repo_root}}/scripts/fullmag_storage.py" cleanup-ephemera --repo-root "{{repo_root}}"{{if dry_run == "true" { " --dry-run" } else { "" } }}

# Close the integrated, drained worktree. Verify service IDs and preserve control and ledger.
worktree-close task_id owner purpose remove_worktree="false":
    @{{storage_python}} "{{repo_root}}/scripts/worktree_lifecycle.py" close --repo-root "{{repo_root}}" --task-id {{quote(task_id)}} --owner {{quote(owner)}} --purpose {{quote(purpose)}}{{if remove_worktree == "true" { " --remove-worktree" } else { "" } }}

# Inventory only. Unqualified targets block apply and require targeted close.
worktree-gc apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/worktree_lifecycle.py" gc --repo-root "{{repo_root}}"{{if apply == "true" { " --apply" } else { "" } }}

# Read volume metadata via attested services or inspect image and service sizes with deep layers.
docker-storage-inventory mode="fast" scope="packages":
    @{{storage_python}} "{{repo_root}}/scripts/docker_storage_inventory.py" --mode {{quote(mode)}} --scope {{quote(scope)}}

# Explicitly re-read the payload of one selected group's current DEV package.
docker-package-metrics project:
    @{{storage_python}} "{{repo_root}}/scripts/docker_storage_inventory.py" --measure-project {{quote(project)}}

# Inventory old image tags. Shared builders and unverified tags are retained.
docker-cache-trim apply="false" keep_images="2" keep_buildkit="25GB":
    @{{storage_python}} "{{repo_root}}/scripts/worktree_lifecycle.py" trim-cache --repo-root "{{repo_root}}" --keep-images {{quote(keep_images)}} --keep-buildkit {{quote(keep_buildkit)}}{{if apply == "true" { " --apply" } else { "" } }}

windows-doctor:
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/setup_fullmag.ps1"

windows-setup:
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/setup_fullmag.ps1" -InstallMissing

# Build a missing/stale native package, then open the empty authoring workspace.
windows-ui frontend="dev" web_port="3197" build="auto" backend_profile="auto":
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag.ps1" -BuildMode "{{build}}" -Frontend "{{frontend}}" -BackendProfile "{{backend_profile}}" -RunMode workspace -WebPort "{{web_port}}"

# Build the native workspace without starting the UI. The fixed storage action
# owns preflight, the native heavy slot and the terminal receipt.
windows-workspace-build backend_profile="dev" frontend="dev" web_port="3197" build="auto":
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag.ps1" -BuildMode "{{build}}" -Frontend "{{frontend}}" -BackendProfile "{{backend_profile}}" -RunMode workspace -WebPort "{{web_port}}" -BuildOnly

# Recover a stale native workspace owner only after Windows process/listener checks.
windows-runtime-recover port="3197":
    @{{storage_python}} "{{repo_root}}/scripts/windows/recover_runtime.py" --repo-root "{{repo_root}}" --web-port "{{port}}"

# Explicit one-shot backend rebuild; does not restart the active workspace.
windows-backend-dev web_port="3197":
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag.ps1" -BuildMode "true" -Frontend "dev" -BackendProfile "dev" -RunMode workspace -WebPort "{{web_port}}" -BuildOnly

# Fixed interpreted checks for development handoff persistence, without Cargo.
verify-windows-development-handoff:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_handoff.py" --repo-root "{{repo_root}}"

# Owned HTTP cancellation protocol proof, pinned to a verified native package.
# Uses fixture-seeded task catalogs; does not qualify Submit, solver, or host release.
verify-compute-cancellation-api build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --compute-cancellation-only --frozen-native-build-id "{{build_id}}"

# Native operator initialization proof; fixture policy is not hardware evidence.
verify-compute-host-initialization build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --compute-host-initialization-only --frozen-native-build-id "{{build_id}}"

# Standalone scheduler component cancellation/drain proof, not service v2 startup.
verify-compute-scheduler-cancellation build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --compute-scheduler-cancellation-only --frozen-native-build-id "{{build_id}}"

# Native observer protocol proof; no unit-test compilation or user-session restart.
verify-windows-development-observer-pause:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --observer-pause-only

# Owned empty/scene consumer proof; never restarts a user's workspace.
verify-windows-development-restart-consumer:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --restart-consumer-only

# Owner-authenticated lease proof in separate owned APIs with controlled frames.
verify-windows-development-consumer-readiness:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --consumer-readiness-only

# Exercise the B consumer pump with an independently verified A API bundle.
verify-windows-development-consumer-pump owner_bundle:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --consumer-pump-owner-bundle "{{owner_bundle}}"

# Refuse native restart while a real FDM CPU run keeps progressing.
verify-windows-development-active-run-refusal owner_bundle:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --active-run-refusal-owner-bundle "{{owner_bundle}}"

# Refuse native restart while a real FDM CPU run is paused, then resume it.
verify-windows-development-active-run-paused-refusal owner_bundle:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --active-run-refusal-owner-bundle "{{owner_bundle}}" --active-run-scenario "paused"

# Exercise the concurrent API Solve versus restart-acquisition admission boundary.
verify-windows-development-start-freeze-race:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --start-freeze-race-only

# Real candidate helper faults in owned processes; no API or unit compilation.
verify-windows-candidate-preparation:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --candidate-preparation-only

# Observe actual runtime-free project archives without compiling unit tests.
verify-windows-project-document:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --project-document-only

# Bind archive and scene-stage proof to one sealed package despite later checkout edits.
verify-windows-project-document-frozen build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --project-document-only --frozen-native-build-id "{{build_id}}"

# Real product workspace and project archive lifecycle without a runtime session.
verify-windows-project-document-browser build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --project-document-only --frozen-native-build-id "{{build_id}}" --project-document-browser

# Preserve a verified old API package for an owned subsequent restart proof.
archive-windows-native-build build_id:
    @{{storage_python}} "{{repo_root}}/scripts/verify_development_backend_api.py" --repo-root "{{repo_root}}" --project-document-only --frozen-native-build-id "{{build_id}}" --archive-frozen-bundle

windows-build backend="fdm" device="cpu" frontend="dev" skip_local_changes="false":
    backend="{{backend}}"; device="{{device}}"; frontend="{{frontend}}"; skip_local_changes="{{skip_local_changes}}"; \
    case "$backend" in backend=*) backend="${backend#backend=}" ;; --backend=*) backend="${backend#--backend=}" ;; esac; \
    case "$device" in device=*) device="${device#device=}" ;; --device=*) device="${device#--device=}" ;; esac; \
    case "$frontend" in frontend=*) frontend="${frontend#frontend=}" ;; --frontend=*) frontend="${frontend#--frontend=}" ;; esac; \
    case "$skip_local_changes" in skip_local_changes=*) skip_local_changes="${skip_local_changes#*=}" ;; --skip_local_changes=*) skip_local_changes="${skip_local_changes#*=}" ;; esac; \
    case "$skip_local_changes" in 1|true|yes|on) skip_local_changes_args=(-SkipLocalChanges) ;; 0|false|no|off) skip_local_changes_args=() ;; *) echo "unsupported skip_local_changes value: $skip_local_changes (expected true or false)" >&2; exit 2 ;; esac; \
    if [ "$backend" = "fem" ]; then \
      powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag_fem.ps1" -BuildMode true -BuildOnly -Frontend "$frontend" -Backend fem -Device "$device" "${skip_local_changes_args[@]}"; \
    else \
      powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag.ps1" -BuildMode true -BuildOnly -Frontend "$frontend" -Backend "$backend" -Device "$device" "${skip_local_changes_args[@]}"; \
    fi

# Run targeted Rust tests in the same Windows-managed FEM container lane.
windows-test-fem device="cpu" package="fullmag-api" filter="remesh":
    device="{{device}}"; package="{{package}}"; filter="{{filter}}"; \
    case "$device" in device=*) device="${device#device=}" ;; --device=*) device="${device#--device=}" ;; esac; \
    case "$package" in package=*) package="${package#package=}" ;; --package=*) package="${package#--package=}" ;; esac; \
    case "$filter" in filter=*) filter="${filter#filter=}" ;; --filter=*) filter="${filter#--filter=}" ;; esac; \
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/run_fullmag_fem.ps1" -BuildMode true -BuildOnly -Backend fem -Device "$device" -TestPackage "$package" -TestFilter "$filter"

ensure-python:
    @set -euo pipefail; \
      mkdir -p "{{repo_root}}/.fullmag/local"; \
      if [ ! -x "{{repo_python}}" ]; then \
        if ! python3 -m venv "{{repo_root}}/.fullmag/local/python"; then \
          echo "cannot create the Fullmag Python environment; install the Python venv/ensurepip package for this interpreter" >&2; exit 1; \
        fi; \
      fi; \
      if ! "{{repo_python}}" -m pip --version >/dev/null 2>&1; then \
        if ! "{{repo_python}}" -m ensurepip --upgrade; then \
          python3 scripts/bootstrap_fullmag_python_pip.py "{{repo_python}}" --wheel-dir /usr/share/python-wheels || { echo "cannot bootstrap pip in the Fullmag Python environment; install the Python venv/ensurepip package for this interpreter" >&2; exit 1; }; \
        fi; \
      fi; \
      if ! "{{repo_python}}" -m pip --version >/dev/null 2>&1; then \
        echo "cannot bootstrap pip in the Fullmag Python environment; ensurepip completed without a usable pip module" >&2; exit 1; \
      fi; \
      stamp="{{repo_root}}/.fullmag/local/python/.dependencies-stamp"; \
      fingerprint="$( { sha256sum "{{repo_root}}/packages/fullmag-py/pyproject.toml" "{{repo_root}}/packages/fullmag-py/uv.lock" 2>/dev/null || true; "{{repo_python}}" --version; } )"; \
      if [ -f "$stamp" ] && cmp -s <(printf '%s\n' "$fingerprint") "$stamp"; then \
        echo "Reusing Fullmag Python dependencies (stamp unchanged)."; \
      else \
        "{{repo_python}}" -m pip install 'numpy>=1.24' 'scipy>=1.10' 'gmsh>=4.12' 'meshio>=5.3' 'trimesh>=4.2' 'h5py>=3.8' 'zarr>=2.18,<3' 'rich>=13.7' 'matplotlib>=3.7' 'Pillow>=10,<13' 'pytest>=9,<10'; \
        printf '%s\n' "$fingerprint" > "$stamp"; \
      fi

verify-relaxation-capability-evidence:
    just ensure-python
    PYTHONDONTWRITEBYTECODE=1 "{{repo_python}}" -m pytest -q scripts/test_validate_relaxation_capability_evidence.py
    "{{repo_python}}" scripts/validate_relaxation_capability_evidence.py docs/specs/capability-matrix-v0.json --repo-root "{{repo_root}}"

build target="fullmag" cpu_only="0":
    bash -euo pipefail -c 'target="{{target}}"; cpu_only="{{cpu_only}}"; case "$target" in target=*) target="${target#target=}" ;; --target=*) target="${target#--target=}" ;; esac; case "$cpu_only" in cpu_only=*) cpu_only="${cpu_only#cpu_only=}" ;; esac; case "$cpu_only" in 1|true|TRUE|on|ON|yes|YES|y|Y) cpu_only="1" ;; 0|false|FALSE|off|OFF|no|NO|n|N|"") cpu_only="0" ;; *) cpu_only="0" ;; esac; if [ "$target" = "fullmag" ]; then FULLMAG_BUILD_CPU_ONLY="$cpu_only" make install-cli; elif [ "$target" = "fullmag-static" ]; then FULLMAG_BUILD_CPU_ONLY="$cpu_only" make install-cli-static; elif [ "$target" = "fullmag-dev" ]; then FULLMAG_BUILD_CPU_ONLY="$cpu_only" make install-cli-dev; elif [ "$target" = "fullmag-host" ]; then make install-cli; elif [ "$target" = "dev-image" ]; then docker compose build dev; elif [ "$target" = "fem-gpu-runtime" ]; then docker compose --profile fem-gpu build fem-gpu; elif [ "$target" = "fem-gpu-runtime-host" ]; then ./scripts/export_fem_gpu_runtime.sh; else echo "unknown build target: $target" >&2; echo "supported targets: fullmag, fullmag-static, fullmag-dev, fullmag-host, dev-image, fem-gpu-runtime, fem-gpu-runtime-host" >&2; exit 1; fi'

build-static-control-room:
    make web-build-static-if-needed

build-desktop:
    cargo build --locked --release -p fullmag-desktop
    mkdir -p "{{local_bin}}"
    cp target/release/fullmag-ui "{{local_bin}}/"

build-desktop-linux-docker:
    ./scripts/build_desktop_linux_container.sh

[positional-arguments]
build-desktop-linux-podman *args:
    @./scripts/build_desktop_linux_podman.sh --source-root "{{repo_root}}" "$@"

[positional-arguments]
test-desktop-linux-podman *args:
    @./scripts/test_desktop_linux_podman.sh --source-root "{{repo_root}}" "$@"

[positional-arguments]
diag-desktop-linux-podman *args:
    @./scripts/test_desktop_linux_podman.sh --source-root "{{repo_root}}" --gui-diag "$@"

[positional-arguments]
run-desktop-linux-podman *args:
    @./scripts/run_desktop_linux_podman.sh --source-root "{{repo_root}}" "$@"

package-installer-linux-docker:
    ./scripts/build_installer_linux_container.sh

[positional-arguments]
build-installer-linux-podman *args:
    @./scripts/build_installer_linux_podman.sh --source-root "{{repo_root}}" "$@"

check-desktop-linux-deps:
    ./scripts/check_linux_desktop_deps.sh

build-desktop-container:
    ./scripts/build_desktop_linux_container.sh

package-installer-linux:
    just package fullmag-portable
    ./scripts/build_installer_linux.sh

package-installer-windows-container:
    ./scripts/windows/build_installer_windows_container.sh

package-installer-windows-docker:
    ./scripts/windows/build_installer_windows_container.sh

package target="fullmag":
    if [ "{{target}}" = "fullmag" ] || [ "{{target}}" = "fullmag-host" ]; then ./scripts/package_fullmag_host.sh; \
    elif [ "{{target}}" = "fullmag-portable" ]; then \
      just ensure-python; \
      if [ ! -x ".fullmag/local/bin/fullmag-bin" ] || [ ! -x ".fullmag/local/bin/fullmag-api" ] || [ ! -e ".fullmag/local/lib/libfullmag_fdm.so.0" ]; then \
        FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 just build fullmag; \
      fi; \
      just build-static-control-room; \
      ./scripts/package_fullmag_portable.sh; \
    \
    else echo "unknown package target: {{target}}" >&2; echo "supported targets: fullmag, fullmag-host, fullmag-portable" >&2; exit 1; fi

check:
    cargo +nightly check --locked --workspace --exclude fullmag-desktop

# Source-only persistence check: does not compile unit/integration tests or solvers.
check-session-persistence:
    cargo check --locked -p fullmag-session --lib

# Source-only API check for application/session adapters; excludes test targets.
check-api-source:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-source-check --repo-root "{{repo_root}}"

# Production API, service and scheduler source check; excludes test targets.
check-api-service-source:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-service-source-check --repo-root "{{repo_root}}"

# Source-only production CLI check; excludes unit tests and native solvers.
check-cli-source:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route cli-source-check --repo-root "{{repo_root}}"

# Cold archive integrity gate; config names exact managed build and saved source.
verify-saved-fem-archive-roundtrip:
    {{storage_python}} "{{repo_root}}/scripts/verify_saved_fem_archive_roundtrip.py" --repo-root "{{repo_root}}"

# Source check for truthful local resource capacity discovery and publication.
check-api-resource-pool:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-resource-pool-check --repo-root "{{repo_root}}"

# Probe host CPU, RAM, storage and optional NVIDIA capacity without publishing.
verify-api-resource-pool-discovery-smoke:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-resource-pool-discovery-smoke --repo-root "{{repo_root}}"

# Run the durable coordinator/runtime-control regression suite through the
# canonical project storage route.
verify-runtime-control:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route runtime-control-tests --repo-root "{{repo_root}}"

# Source check for the one-shot accepted-run worker process binary.
check-api-accepted-worker:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-worker-check --repo-root "{{repo_root}}"

# Compile and run the isolated supervisor slot/process reconciliation regressions.
verify-api-accepted-supervisor:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-tests --repo-root "{{repo_root}}"

# Build both accepted-runtime binaries and run the durable subprocess E2E.
verify-api-accepted-supervisor-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-e2e --repo-root "{{repo_root}}"

verify-api-accepted-supervisor-cancel-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-cancel-e2e --repo-root "{{repo_root}}"

verify-api-accepted-supervisor-prestart-cancel-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-prestart-cancel-e2e --repo-root "{{repo_root}}"

verify-api-accepted-supervisor-automatic-retry-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-automatic-retry-e2e --repo-root "{{repo_root}}"

verify-api-accepted-supervisor-retry-recovery-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-retry-recovery-e2e --repo-root "{{repo_root}}"

verify-api-accepted-supervisor-process-exit-recovery-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-supervisor-process-exit-recovery-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-pool-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-pool-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-discovery-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-discovery-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-persistent-cursor-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-persistent-cursor-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-parallel-resources-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-parallel-resources-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-resource-pool-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-resource-pool-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-dynamic-resource-pool-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-dynamic-resource-pool-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-resident-discovery-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-resident-discovery-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-resident-drain-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-resident-drain-e2e --repo-root "{{repo_root}}"

verify-api-accepted-scheduler-retry-e2e:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-accepted-scheduler-retry-e2e --repo-root "{{repo_root}}"

# Run the narrowly scoped API preparation materialization route regressions.
verify-api-preparation:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-preparation-tests --repo-root "{{repo_root}}"

# Run runtime-free project document and durable Submit HTTP regressions.
verify-api-project-runs:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-project-run-tests --repo-root "{{repo_root}}"

# Run current-session recovery isolation HTTP regressions.
verify-api-recovery:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-recovery-tests --repo-root "{{repo_root}}"

# Run the SceneResource preservation contract through the API source test route.
verify-api-scene-resource:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-scene-resource-tests --repo-root "{{repo_root}}"

# Run the SceneDocument-to-builder preservation contract in fullmag-authoring.
verify-authoring-contracts:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route authoring-contract-tests --repo-root "{{repo_root}}"

# Run the SceneDocument-to-builder preservation contract in fullmag-authoring.
verify-authoring-scene-adapter:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route authoring-scene-adapter-tests --repo-root "{{repo_root}}"

# Daily OpenAPI source generation uses the already-running fixed DEV services.
generate-api-openapi source_root="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" codegen-openapi {{if source_root == "" { "" } else { "--source-root " + quote(source_root) } }}

# Explicit legacy release/CI route. It is never the daily Docker DEV path.
generate-api-openapi-legacy:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route api-openapi-codegen --repo-root "{{repo_root}}"

# Read-only diagnostic export from a terminal, verified BuildRunner package.
# This route builds nothing; the helper validates paths and records its result.
export-runner-openapi job_id expected_commit:
    {{storage_python}} "{{repo_root}}/scripts/export_runner_openapi.py" --repo-root "{{repo_root}}" --job-id "{{job_id}}" --expected-commit "{{expected_commit}}"

# WIP admission is explicit and bound to both immutable content identities.
export-runner-openapi-snapshot job_id expected_commit source_digest native_snapshot_sha256:
    {{storage_python}} "{{repo_root}}/scripts/export_runner_openapi.py" --repo-root "{{repo_root}}" --job-id "{{job_id}}" --expected-commit "{{expected_commit}}" --source-digest "{{source_digest}}" --native-snapshot-sha256 "{{native_snapshot_sha256}}"

# Lightweight generated client and production source checks; no unit builds.
generate-control-room-client dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route generate-client --repo-root "{{repo_root}}" {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

check-control-room-production-source dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route production-source --repo-root "{{repo_root}}" {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

# Interpreted Node contract checks in isolated managed fixtures; no unit builds.
verify-control-room-explorer-physics:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route explorer-physics-reporting-check --repo-root "{{repo_root}}"

verify-control-room-typecheck-cli:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route typecheck-cli-check --repo-root "{{repo_root}}"

verify-control-room-openapi-import:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route openapi-import-check --repo-root "{{repo_root}}"

check-control-room-api-hygiene dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route api-hygiene --repo-root "{{repo_root}}" {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

verify-control-room-resource-client-cache:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route resource-client-cache-check --repo-root "{{repo_root}}"

# Actual browser interaction on an isolated managed frontend source snapshot.
# Responses are fixtures; this is neither a backend runtime nor a solver gate.
verify-pinned-dataset-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}"

# Full Inspector CI smoke against controlled HTTP in an isolated workspace.
verify-inspector-routing-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3261 --scenario inspector-routing

# Real Study profile component/facade against controlled HTTP; no solver gate.
verify-study-execution-profile-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3256 --scenario study-execution-profile

# Full current workspace against an explicitly pinned disposable managed API.
verify-antenna-workspace-browser dependency_workspace="":
    @{{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3274 --scenario antenna-workspace-authoring{{if dependency_workspace != "" { ' --dependency-workspace "' + dependency_workspace + '"' } else { "" } }}

# Regional source creation through production Inspectors and controlled HTTP.
verify-antenna-regional-drive-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3272 --scenario antenna-regional-drive

# Production Explorer tree against controlled scene inputs; no solver or unit builds.
verify-explorer-physics-reporting-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3259 --scenario explorer-physics-reporting

# Production preparation status, Inspector and viewport; controlled preparation, no solver.
verify-preparation-workspace-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3268 --scenario preparation-workspace

# Production antenna Inspector and resource hooks in an isolated browser fixture.
verify-antenna-source-spectrum-browser dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3265 --scenario antenna-source-spectrum {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

# Common immutable artifact carriers through production FMVP6/FMMT2 transport and WebGL.
verify-artifact-field-overlay-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3276 --scenario artifact-field-overlay

verify-antenna-visualization-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3262 --scenario antenna-visualization

verify-antenna-external-lead-inspection-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3252 --scenario antenna-external-lead-inspection

# Production CPW primitive layer, WebGL, placement and geometry lifecycle.
verify-antenna-cpw-viewport-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3260 --scenario antenna-cpw-viewport

# Sampling/targets on a confirmed restored model; no solver or unit build.
verify-antenna-solve-targets-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3256 --scenario antenna-solve-targets

# Production microstrip/CPW draft transactions in an isolated browser fixture.
verify-antenna-microstrip-stations-browser dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3253 --scenario antenna-microstrip-stations {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

verify-antenna-drive-editor-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3265 --scenario antenna-drive-editor

# Production Object material scope/ACK lifecycle with controlled HTTP.
verify-object-material-editor-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3266 --scenario object-material-editor

# Production transport draft/conflict lifecycle; controlled HTTP, no native solve.
verify-antenna-transport-drafts-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3254 --scenario antenna-transport-drafts

# Read-only production port diagnostics with controlled scoped HTTP.
verify-antenna-port-diagnostics-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3263 --scenario antenna-port-diagnostics

# Production existing-port authoring with delayed scoped HTTP acknowledgements.
verify-antenna-port-editor-browser dependency_workspace="":
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3264 --scenario antenna-port-editor {{if dependency_workspace != "" { "--dependency-workspace \"" + dependency_workspace + "\"" } else { "" } }}

# Production primitive color preferences and Object/Airbox Inspector stability.
verify-primitive-color-inspector-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3257 --scenario primitive-color-inspector

# Actual production Inspector actions against controlled staged/live/read-only sessions.
verify-inspector-actions-browser:
    {{storage_python}} "{{repo_root}}/scripts/verify_pinned_dataset_browser.py" --repo-root "{{repo_root}}" --port 3257 --scenario inspector-actions

lint-control-room-source:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route lint --repo-root "{{repo_root}}"

doctor-control-room-source:
    {{storage_python}} "{{repo_root}}/scripts/verify_control_room_sources.py" --route react-doctor --repo-root "{{repo_root}}"


# Run only after the operator has allowed compilation of these regression tests.
verify-session-persistence:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --repo-root "{{repo_root}}"

# Source-only application crate check; uses the dedicated canonical-storage
# route and does not compile unit/integration tests.
check-project-application:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route project-application-check --repo-root "{{repo_root}}"

# Reserved for explicit test permission; kept separate from the source check.
verify-project-application:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route project-application-test --repo-root "{{repo_root}}"

# Managed compile check for the shared CLI, Python and desktop Open entrypoints.
check-project-entrypoints:
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route project-entrypoint-check --repo-root "{{repo_root}}"

# Managed runtime-free API smoke with source identity, bounded HTTP scope and
# controlled process-restart project reconnect.
verify-project-run-restart:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_api_runtime.py" --include-project-run --repo-root "{{repo_root}}"

verify-project-api-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_api_runtime.py" --repo-root "{{repo_root}}"

# Managed production-process proof for local capacity discovery, durable pool
# publication, scheduler admission, worker execution, and exact lease release.
verify-api-resource-discovery-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_resource_discovery_runtime.py" --repo-root "{{repo_root}}"

# Managed production-process proof for immutable accepted-run FEM preparation,
# its dedicated Meshing lease, native mesh/space receipt, and lease release.
verify-api-accepted-fem-preparation-runtime:
    docker compose run --rm --no-deps fem-cpu bash -lc 'set -euo pipefail; cd /workspace; route_root="${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/accepted-fem-preparation-runtime"; python3 scripts/verify_accepted_fem_preparation_runtime.py --repo-root /workspace --build-root "$route_root/build" --output-root "$route_root/evidence"'

verify-api-accepted-fdm-gpu-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_accepted_fdm_gpu_runtime.py" --repo-root "{{repo_root}}"

# Managed realtime transport smoke with an empty scratch session.  This checks
# the websocket handshake and after_seq reconnect without starting a solver.
verify-project-realtime-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_api_runtime.py" --include-websocket --repo-root "{{repo_root}}"

# Managed active-run runtime smoke with source identity and reconnect continuity.
verify-project-active-run-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_active_run_runtime.py" --repo-root "{{repo_root}}"

# Real FDM CPU active-run smoke from an explicitly pinned native Windows package.
verify-windows-frozen-active-run-runtime build_id:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_active_run_runtime.py" --repo-root "{{repo_root}}" --frozen-native-build-id "{{build_id}}"

# Managed runtime-free CLI smoke for the shared project Open entrypoint.
verify-project-entrypoint-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_entrypoint_runtime.py" --repo-root "{{repo_root}}"

# Managed runtime-free Python binding smoke for the shared project Open entrypoint.
verify-project-python-runtime:
    {{storage_python}} "{{repo_root}}/scripts/verify_project_python_runtime.py" --repo-root "{{repo_root}}"

test:
    cargo +nightly test --locked --workspace --exclude fullmag-desktop

run-topological-charge-skyrmion-smoke device="cpu":
    mode="{{device}}"; \
    case "$mode" in cpu|CPU|0) ;; *) echo "unsupported topological-charge smoke device: $mode (expected cpu)" >&2; exit 2 ;; esac; \
    cargo test --locked -p fullmag-api analysis::topological_charge::tests::analytic_neel_skyrmion_integrates_to_unit_charge_with_known_orientation -- --exact

verify-topological-charge-fdm-runtime api_port="18187":
    just ensure-python
    just build fullmag
    bash -euo pipefail -c '\
      report_dir="{{repo_root}}/.fullmag/reports/topological-charge/fdm"; \
      api_url="http://localhost:{{api_port}}"; \
      mkdir -p "$report_dir"; \
      sim_pid=""; \
      cleanup() { if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then kill "$sim_pid" >/dev/null 2>&1 || true; wait "$sim_pid" >/dev/null 2>&1 || true; fi; }; \
      trap cleanup EXIT INT TERM; \
      PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" FULLMAG_API_PORT="{{api_port}}" FULLMAG_TOPOLOGICAL_CHARGE_BACKEND=fdm fullmag --dev -i examples/topological_charge_runtime.py > "$report_dir/runtime.log" 2>&1 & \
      sim_pid=$!; \
      for _ in $(seq 1 120); do \
        curl -fsS "$api_url/v2/sessions/current/status" >/dev/null 2>&1 && break; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 120 "$report_dir/runtime.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$api_url/v2/sessions/current/status" >/dev/null; \
      object_id="$(python3 -c "import json, urllib.request; value=json.load(urllib.request.urlopen(\"$api_url/v2/sessions/current/model/scene\")); print(value[\"objects\"][0][\"id\"])" )"; \
      for _ in $(seq 1 120); do \
        if python3 scripts/capture_topological_charge_runtime.py --api-base-url "$api_url" --object-id "$object_id" --scenario fdm --output "$report_dir/summary.json" >/dev/null 2>&1 && python3 scripts/validate_topological_charge_runtime.py "$report_dir/summary.json" >/dev/null 2>&1; then break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 120 "$report_dir/runtime.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      python3 scripts/capture_topological_charge_runtime.py --api-base-url "$api_url" --object-id "$object_id" --scenario fdm --output "$report_dir/summary.json"; \
      python3 scripts/validate_topological_charge_runtime.py "$report_dir/summary.json"'

verify-topological-charge-fem-runtime api_port="18188":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      report_dir="{{repo_root}}/.fullmag/reports/topological-charge/fem-p1"; \
      api_url="http://localhost:{{api_port}}"; \
      mkdir -p "$report_dir"; \
      sim_pid=""; \
      cleanup() { if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then kill "$sim_pid" >/dev/null 2>&1 || true; wait "$sim_pid" >/dev/null 2>&1 || true; fi; }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION=cpu FULLMAG_API_PORT="{{api_port}}" FULLMAG_TOPOLOGICAL_CHARGE_BACKEND=fem "{{gpu_runtime_bin}}" --dev -i examples/topological_charge_runtime.py > "$report_dir/runtime.log" 2>&1 & \
      sim_pid=$!; \
      for _ in $(seq 1 240); do \
        curl -fsS "$api_url/v2/sessions/current/status" >/dev/null 2>&1 && break; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 160 "$report_dir/runtime.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$api_url/v2/sessions/current/status" >/dev/null; \
      object_id="$(python3 -c "import json, urllib.request; value=json.load(urllib.request.urlopen(\"$api_url/v2/sessions/current/model/scene\")); print(value[\"objects\"][0][\"id\"])" )"; \
      for _ in $(seq 1 240); do \
        if python3 scripts/capture_topological_charge_runtime.py --api-base-url "$api_url" --object-id "$object_id" --scenario fem_p1 --output "$report_dir/summary.json" >/dev/null 2>&1 && python3 scripts/validate_topological_charge_runtime.py "$report_dir/summary.json" >/dev/null 2>&1; then break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 160 "$report_dir/runtime.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      python3 scripts/capture_topological_charge_runtime.py --api-base-url "$api_url" --object-id "$object_id" --scenario fem_p1 --output "$report_dir/summary.json"; \
      python3 scripts/validate_topological_charge_runtime.py "$report_dir/summary.json"'

verify-topological-charge-cross-backend:
    just verify-topological-charge-fdm-runtime
    just verify-topological-charge-fem-runtime
    python3 scripts/compare_topological_charge_runtime.py --fdm .fullmag/reports/topological-charge/fdm/summary.json --fem .fullmag/reports/topological-charge/fem-p1/summary.json --output .fullmag/reports/topological-charge/cross-backend/summary.json
    python3 scripts/validate_topological_charge_runtime.py .fullmag/reports/topological-charge/cross-backend/summary.json

test-desktop:
    just check-desktop-linux-deps
    cargo +nightly test -p fullmag-desktop

repo-check:
    python3 scripts/check_repo_consistency.py

verify-fem-meshing-production:
    bash scripts/verify_fem_meshing_production.sh

verify-fem-mixed-p1-capability-contract:
    {{storage_python}} scripts/validate_mixed_p1_capability_contract.py
    {{storage_python}} -m unittest scripts.test_validate_mixed_p1_capability_contract
    {{storage_python}} "{{repo_root}}/scripts/verify_session_persistence.py" --route fem-capability-contract --repo-root "{{repo_root}}"

verify-fem-mixed-prism-airbox-runtime:
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      canonical="tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py"; \
      runtime_manifest=".fullmag/runtimes/fem-gpu-host/manifest.json"; \
      git_common_dir="$(git rev-parse --path-format=absolute --git-common-dir)"; \
      managed_python="$(dirname "$git_common_dir")/.fullmag/local/python/bin/python"; \
      if [ ! -x "$managed_python" ]; then echo "shared Fullmag Python interpreter is missing: $managed_python" >&2; exit 2; fi; \
      "$managed_python" -c "import numpy, scipy, gmsh, meshio, trimesh, h5py, zarr"; \
      durable_root="${FULLMAG_MIXED_PRISM_AIRBOX_DURABLE_ROOT:-/mnt/fullmag-zfn2-native}"; \
      report_root="${FULLMAG_MIXED_PRISM_AIRBOX_REPORT_ROOT:-${durable_root}/reports/fullmag/fem-mixed-prism-airbox-runtime}"; \
      source scripts/lib/managed_fem_native_storage.sh; \
      resolve_managed_fem_native_storage; \
      source scripts/lib/managed_fem_runtime_storage.sh; \
      source scripts/lib/managed_fem_report_storage.sh; \
      run_dir="$(create_managed_fem_report_run_root \
        "$durable_root" "$report_root" \
        "$FULLMAG_NATIVE_BUILD_IMAGE" \
        "/sys/block")"; \
      echo "mixed prism-airbox report root: $run_dir"; \
      temp_dir="$(mktemp -d "${TMPDIR:-/tmp}/fullmag-mixed-prism-airbox-runtime.XXXXXX")"; \
      cleanup() { rm -rf "$temp_dir"; }; \
      trap cleanup EXIT INT TERM; \
      bounded="$temp_dir/relax_projected_gradient_bb.max_steps_1.py"; \
      python3 scripts/verify_fem_mixed_prism_airbox_runtime.py prepare \
        "$canonical" "$bounded" --evidence "$run_dir/source.v1.json"; \
      python3 scripts/capture_source_snapshot_identity.py \
        --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$run_dir/source-snapshot.v2.json"; \
      cp "$bounded" "$run_dir/bounded_scenario.py"; \
      cp -L "$runtime_manifest" "$run_dir/runtime-manifest.v3.json"; \
      mkdir -p "$run_dir/cpu" "$run_dir/gpu"; \
      python3 scripts/capture_source_snapshot_identity.py \
        --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_dir/source-snapshot.v2.json"; \
      FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_PYTHON="$managed_python" just fem-managed-headless cpu "$bounded" "$run_dir/cpu/artifacts" \
        2>&1 | tee "$run_dir/cpu/runtime.log"; \
      cmp "$runtime_manifest" "$run_dir/runtime-manifest.v3.json"; \
      python3 scripts/verify_fem_mixed_prism_airbox_runtime.py validate \
        "$canonical" "$run_dir/bounded_scenario.py" "$run_dir/cpu/artifacts" \
        --device cpu --runtime-log "$run_dir/cpu/runtime.log" \
        --runtime-manifest "$runtime_manifest" \
        --source-snapshot "$run_dir/source-snapshot.v2.json" \
        --output "$run_dir/cpu/summary.v4.json"; \
      python3 scripts/capture_source_snapshot_identity.py \
        --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_dir/source-snapshot.v2.json"; \
      FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_PYTHON="$managed_python" just fem-managed-headless gpu "$bounded" "$run_dir/gpu/artifacts" \
        2>&1 | tee "$run_dir/gpu/runtime.log"; \
      cmp "$runtime_manifest" "$run_dir/runtime-manifest.v3.json"; \
      python3 scripts/verify_fem_mixed_prism_airbox_runtime.py validate \
        "$canonical" "$run_dir/bounded_scenario.py" "$run_dir/gpu/artifacts" \
        --device gpu --runtime-log "$run_dir/gpu/runtime.log" \
        --runtime-manifest "$runtime_manifest" \
        --source-snapshot "$run_dir/source-snapshot.v2.json" \
        --output "$run_dir/gpu/summary.v4.json"; \
      python3 scripts/capture_source_snapshot_identity.py \
        --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_dir/source-snapshot.v2.json"; \
      python3 scripts/verify_fem_mixed_prism_airbox_runtime.py compare \
        --cpu-summary "$run_dir/cpu/summary.v4.json" \
        --gpu-summary "$run_dir/gpu/summary.v4.json" \
        --cpu-artifacts "$run_dir/cpu/artifacts" \
        --gpu-artifacts "$run_dir/gpu/artifacts" \
        --runtime-manifest "$runtime_manifest" \
        --output "$run_dir/summary.v3.json" \
        --csv-output "$run_dir/comparison.v3.csv"; \
      cmp "$runtime_manifest" "$run_dir/runtime-manifest.v3.json"; \
      echo "validated managed CPU/GPU mixed prism-airbox runtime evidence: $run_dir/summary.v3.json"'

verify-fem-mixed-p1-native-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_mixed_p1_contract fem_mesh_contract fem_mfem_context_contract fem_material_fields_contract fem_element_quadrature_material_contract fem_step_metrics_contract fem_exchange_contract fem_gpu_state_runtime_contract fem_source_facade_gpu_state_contract fem_transfer_audit fem_demag_poisson_contract fem_cuda_demag_robin_energy_contract fem_cuda_demag_timing_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cpu ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mixed_p1_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cuda ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mixed_p1_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mesh_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mfem_context_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_material_fields_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_element_quadrature_material_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_step_metrics_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_exchange_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_state_runtime_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_source_facade_gpu_state_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_transfer_audit && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_demag_poisson_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_demag_robin_energy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_demag_timing_contract'
verify-fem-mixed-p1-local-interactions-native-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_mixed_p1_contract fem_mesh_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_MIXED_P1_LOCAL_INTERACTIONS_ONLY=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mixed_p1_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mesh_contract'

verify-fem-mixed-p1-uniaxial-native-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_mixed_p1_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_MIXED_P1_ANISOTROPY_ONLY=1 FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cpu ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mixed_p1_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_MIXED_P1_ANISOTROPY_ONLY=1 FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cuda ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mixed_p1_contract'

# MESH-GATE-002: cross-backend PBC matrix contract. Managed runtime evidence
# is deliberately supplied by the case artifacts, not inferred by this recipe.
verify-fdm-pbc-production:
    cargo test --locked -p fullmag-engine --lib periodic --no-fail-fast
    cargo test --locked -p fullmag-plan --lib fdm_pbc --no-fail-fast
    cargo test --locked -p fullmag-runner --lib stale_resolved_periodic_workspace --no-fail-fast
    python3 scripts/verify_pbc_production_matrix.py --manifest scripts/pbc_production_matrix.v1.json

# M3 CPU reference gate. The public Python -> ProblemIR -> planner -> runner
# workload proves exact 300 K continuation through the built resume-json process.
verify-fdm-transient-spin-m3-reference:
    cargo build --locked -p fullmag-cli --bin fullmag
    mkdir -p ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/m3-pytest; \
    fullmag_bin="${CARGO_TARGET_DIR:-target}/debug/fullmag"; \
    TMPDIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/m3-pytest PYTHONPATH=packages/fullmag-py/src \
      python3 scripts/verify_fdm_transient_spin_m3_public_e2e.py --fullmag "$fullmag_bin"
    cargo test --locked -p fullmag-engine --lib transient_spin --no-fail-fast
    cargo test --locked -p fullmag-runner --lib coupled_ars232 --no-fail-fast
    cargo test --locked -p fullmag-runner --lib adaptive_norm_detects_each_dimensional_observable_family --no-fail-fast
    cargo test --locked -p fullmag-runner --lib coupled_trial_failures_rollback_llg_transport_and_thermal_state --no-fail-fast
    cargo test --locked -p fullmag-runner --lib public_reference_resume_matches_uninterrupted_runner_artifact --no-fail-fast
    cargo test --locked -p fullmag-runner --lib coupled_checkpoint_restore_rejects_incomplete_state_without_mutating_workflow --no-fail-fast
    cargo test --locked -p fullmag-api session_checkpoint_create_captures_live_magnetization --no-fail-fast
    cargo test --locked -p fullmag-api legacy_checkpoint_fails_closed_for_active_coupled_m3_session --no-fail-fast
    cargo test --locked -p fullmag-api coupled_m3_restore_rejects_every_identity_and_state_shape_mismatch_without_mutation --no-fail-fast
    cargo test --locked -p fullmag-plan --lib resolves_transient_fdm_cpu_double_with_physical_capacitance_and_versions --no-fail-fast
    cargo test --locked -p fullmag-plan --lib transient_reference_execution_rejects_non_strict_mode --no-fail-fast
    cargo test --locked -p fullmag-runner --lib coupled_checkpoint_rejects_each_public_identity_mismatch --no-fail-fast
    cargo test --locked -p fullmag-api api_rejects_missing_or_malformed_coupled_identity_classes --no-fail-fast
    cargo test --locked -p fullmag-cli cli_parses_exact_coupled_checkpoint_resume_entrypoint --no-fail-fast
    cargo test --locked -p fullmag-cli cli_resume_unwraps_only_the_exact_backend_state_envelope --no-fail-fast
    TMPDIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/m3-pytest PYTHONPATH=packages/fullmag-py/src \
      python3 -m pytest packages/fullmag-py/tests/test_spin_drift_diffusion.py -q

# Managed CPU FDM graph-realization gate.  The fixture executes the public
# ProblemIR -> planner -> runner path inside the managed FEM/CPU image and
# checks that the emitted artifact contains a concrete cell-mask digest.  It
# is a provenance/runtime gate, not a CUDA performance or physics-equivalence
# qualification.
verify-fdm-physics-graph-runtime:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu bash -lc 'cd /workspace && FULLMAG_FDM_EXECUTION=cpu CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-physics-graph-runtime CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --test physics_graph_runtime -- --nocapture'

# E4/D1: FDM multilayer convolution contract and managed runtime gates.
verify-fdm-multilayer-demag-contract:
    just ensure-python
    PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" "{{repo_python}}" -m pytest -q -p no:cacheprovider tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/test_verify.py tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/test_runtime.py
    python3 tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/verify.py >/dev/null
    docker compose --profile fem-gpu run --rm --no-deps -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fdm-multilayer-contract && cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fullmag_fdm multilayer_abi_v2_contract multilayer_create_v2_contract batched_demag_fft_contract && ctest --test-dir "$build_dir/backends/fdm" --output-on-failure -R "fdm_multilayer_abi_v2_contract|fdm_multilayer_create_v2_contract|fdm_batched_demag_fft_contract" && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-multilayer-demag-contract CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-demag --tests -- --nocapture'

verify-fdm-multilayer-demag-runtime lane="cpu-fp64":
    bash -euo pipefail -c '\
      lane="{{lane}}"; \
      report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; \
      mkdir -p "$report_parent"; \
      report_parent="$(realpath "$report_parent")"; \
      run_root="$(mktemp -d "$report_parent/demag-${lane}.run.XXXXXXXX")"; \
      status_file="$run_root/status.json"; \
      write_status() { printf "{\"status\":\"not_qualified\",\"lane\":\"%s\",\"reason_code\":\"%s\"}\n" "$lane" "$1" > "$status_file"; }; \
      write_qualified() { printf "{\"status\":\"qualified\",\"lane\":\"%s\",\"artifact\":\"%s\",\"scientific_report\":\"%s\"}\n" "$lane" "$run_root/runtime.json" "$run_root/scientific-qualification.json" > "$status_file"; }; \
      finish() { status=$?; set +e; if [ -f "$run_root/source-snapshot.v1.json" ] && [ ! -f "$run_root/source-snapshot-post.v1.json" ]; then if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_root/source-snapshot.v1.json" --output "$run_root/source-snapshot-post.v1.json" >/dev/null 2>&1; then [ -f "$status_file" ] || write_status "source_drift_after_runtime"; status=3; fi; fi; if [ "$status" -ne 0 ] && [ ! -f "$status_file" ]; then write_status "cpu_runtime_unclassified_failure"; fi; chmod -R a-w "$run_root" 2>/dev/null || true; exit "$status"; }; \
      trap finish EXIT INT TERM; \
      case "$lane" in \
        cpu-fp64) ;; \
        cuda-fp64|cuda-fp32) reason="cuda_managed_artifact_missing"; if ! command -v nvidia-smi >/dev/null 2>&1 || ! nvidia-smi -L >/dev/null 2>&1; then reason="cuda_device_unavailable"; elif [ -x "{{gpu_runtime_bin}}" ] && [ -f "{{gpu_runtime_manifest}}" ]; then reason="cuda_lane_artifact_not_qualified"; fi; write_status "$reason"; echo "not_qualified: $reason ($lane)" >&2; exit 3 ;; \
        *) write_status "unsupported_lane"; echo "unsupported multilayer runtime lane: $lane" >&2; exit 2 ;; \
      esac; \
      ab_script="${FULLMAG_FDM_MULTILAYER_AB_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario.py}"; \
      a_only_script="${FULLMAG_FDM_MULTILAYER_A_ONLY_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_a_only.py}"; b_only_script="${FULLMAG_FDM_MULTILAYER_B_ONLY_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_b_only.py}"; \
      l1_script="${FULLMAG_FDM_MULTILAYER_L1_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l1.py}"; l2_identity_script="${FULLMAG_FDM_MULTILAYER_L2_IDENTITY_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_identity.py}"; transfer_script="${FULLMAG_FDM_MULTILAYER_TRANSFER_SCENARIO:-tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_unequal_small.py}"; \
      if [ -z "$a_only_script" ] || [ -z "$b_only_script" ]; then write_status "control_scenarios_missing"; echo "not_qualified: control_scenarios_missing (set FULLMAG_FDM_MULTILAYER_A_ONLY_SCENARIO and FULLMAG_FDM_MULTILAYER_B_ONLY_SCENARIO)" >&2; exit 3; fi; \
      for script in "$ab_script" "$a_only_script" "$b_only_script" "$l1_script" "$l2_identity_script" "$transfer_script"; do if [ ! -f "$script" ]; then write_status "scenario_missing"; echo "not_qualified: scenario_missing:$script" >&2; exit 3; fi; done; \
      if cmp -s "$ab_script" "$a_only_script" || cmp -s "$ab_script" "$b_only_script" || cmp -s "$a_only_script" "$b_only_script"; then write_status "control_scenarios_not_distinct"; echo "not_qualified: control_scenarios_not_distinct" >&2; exit 3; fi; \
      just ensure-python || { write_status "cpu_runtime_python_setup_failed"; exit 3; }; \
      if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$run_root/source-snapshot.v1.json"; then write_status "cpu_runtime_source_snapshot_failed"; exit 3; fi; \
      source_commit="$(jq -er ".head_commit_full" "$run_root/source-snapshot.v1.json")" || { write_status "cpu_runtime_source_snapshot_invalid"; exit 3; }; source_worktree_state="$(jq -er "if .source_snapshot_dirty then \"dirty\" else \"clean\" end" "$run_root/source-snapshot.v1.json")" || { write_status "cpu_runtime_source_snapshot_invalid"; exit 3; }; source_snapshot_sha256="$(jq -er ".source_snapshot_sha256" "$run_root/source-snapshot.v1.json")" || { write_status "cpu_runtime_source_snapshot_invalid"; exit 3; }; \
      FULLMAG_SOURCE_GIT_COMMIT="$source_commit" FULLMAG_SOURCE_WORKTREE_STATE="$source_worktree_state" FULLMAG_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 just build target=fullmag cpu_only=1 || { write_status "cpu_runtime_build_failed"; exit 3; }; \
      if [ ! -x "{{local_bin}}/fullmag" ]; then write_status "cpu_runtime_binary_missing"; exit 3; fi; \
      hash_inputs() { sha256sum "{{local_bin}}/fullmag" tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json "$ab_script" "$a_only_script" "$b_only_script" "$l1_script" "$l2_identity_script" "$transfer_script" tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/measure_runtime.py tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/runtime_verify.py scripts/capture_source_snapshot_identity.py scripts/verify_fdm_multilayer_independent_oracle.py scripts/verify_fdm_multilayer_transfer_parity.py justfile > "$1"; }; \
      hash_inputs "$run_root/input-sha256.txt" || { write_status "cpu_runtime_input_hash_failed"; exit 3; }; \
      run_case() { case_id="$1"; script="$2"; output="$run_root/$case_id/artifacts"; mkdir -p "$output"; FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_API_PORT=0 FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION=cpu FULLMAG_DISABLE_PREVIEW_3D=1 FULLMAG_DISABLE_CHARTS=1 "{{local_bin}}/fullmag" "$script" --backend fdm --headless --json --output-dir "$output" 2>&1 | tee "$run_root/$case_id/runtime.log"; }; \
      run_case ab "$ab_script" || { write_status "cpu_runtime_failed:ab"; exit 3; }; run_case a-only "$a_only_script" || { write_status "cpu_runtime_failed:a-only"; exit 3; }; run_case b-only "$b_only_script" || { write_status "cpu_runtime_failed:b-only"; exit 3; }; \
      run_case oracle-l1 "$l1_script" || { write_status "cpu_runtime_failed:oracle-l1"; exit 3; }; run_case oracle-l2 "$l2_identity_script" || { write_status "cpu_runtime_failed:oracle-l2"; exit 3; }; run_case transfer-l2 "$transfer_script" || { write_status "cpu_runtime_failed:transfer-l2"; exit 3; }; \
      for case_id in ab a-only b-only oracle-l1 oracle-l2 transfer-l2; do if [ ! -f "$run_root/$case_id/artifacts/metadata.json" ]; then write_status "runtime_artifacts_missing:$case_id"; echo "not_qualified: runtime_artifacts_missing:$case_id" >&2; exit 3; fi; done; \
      measurement_script="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/measure_runtime.py"; verifier_script="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/runtime_verify.py"; \
      if ! PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" "{{repo_python}}" -m tests.standard_problems.mumag.sp4.fdm.multilayer_convolution.measure_runtime "$run_root/ab/artifacts" "$run_root/a-only/artifacts" "$run_root/b-only/artifacts" "$run_root/runtime.json"; then write_status "cpu_runtime_measurement_failed"; exit 3; fi; \
      if ! PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" "{{repo_python}}" -m tests.standard_problems.mumag.sp4.fdm.multilayer_convolution.runtime_verify "$run_root/runtime.json" --artifact-only --source-snapshot "$run_root/source-snapshot.v1.json" > "$run_root/runtime-verification.json"; then write_status "cpu_fp64_runtime_identity_invalid"; exit 3; fi; \
      for case_id in oracle-l1 oracle-l2 transfer-l2; do if ! jq -e --slurpfile runtime "$run_root/runtime.json" ".build_identity == \$runtime[0].build_identity" "$run_root/$case_id/artifacts/metadata.json" >/dev/null; then write_status "cpu_oracle_build_identity_mismatch:$case_id"; exit 3; fi; done; \
      oracle_exit=0; PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_independent_oracle.py --artifact "$run_root/oracle-l1/artifacts" --artifact "$run_root/oracle-l2/artifacts" --max-target-cells 8192 --max-energy-cells 8192 --output "$run_root/independent-oracle.json" > "$run_root/independent-oracle.log" 2>&1 || oracle_exit=$?; \
      if [ "$oracle_exit" -ne 3 ] || ! jq -e '"'"'.qualification_status == "blocked" and .coverage.l1_self == true and .coverage.l2_plus_minus_z == true and .coverage.l2_unequal_thickness == false and (.errors | length) == 0 and (.reports | length) == 2 and all(.reports[]; .qualification_status == "qualified")'"'"' "$run_root/independent-oracle.json" >/dev/null; then write_status "independent_oracle_not_qualified"; cat "$run_root/independent-oracle.log" >&2; exit 3; fi; \
      printf "%s\n" "independent_oracle_incomplete_without_transfer" > "$run_root/independent-oracle-coverage-note.txt"; \
      if ! PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_transfer_parity.py "$run_root/transfer-l2/artifacts" --max-target-cells 128 --max-energy-cells 4096 --json-output "$run_root/transfer-parity.json" > "$run_root/transfer-parity.log" 2>&1; then write_status "transfer_parity_not_qualified"; cat "$run_root/transfer-parity.log" >&2; exit 3; fi; \
      jq -e '"'"'.qualification_status == "qualified"'"'"' "$run_root/transfer-parity.json" >/dev/null || { write_status "transfer_parity_not_qualified"; exit 3; }; \
      control_rtol="$(jq -er '"'"'.cpu_fp64_vs_direct.rtol'"'"' tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json)" || { write_status "cpu_thresholds_invalid"; exit 3; }; \
      jq -e --argjson tolerance "$control_rtol" '"'"'.outputs.coupling_reciprocity_relative_error >= 0 and .outputs.coupling_reciprocity_relative_error <= $tolerance'"'"' "$run_root/runtime.json" >/dev/null || { write_status "control_reciprocity_not_qualified"; exit 3; }; \
      jq -n --slurpfile runtime "$run_root/runtime-verification.json" --slurpfile oracle "$run_root/independent-oracle.json" --slurpfile transfer "$run_root/transfer-parity.json" --argjson control_reciprocity_tolerance "$control_rtol" '"'"'{schema_version:"fdm_multilayer_cpu_scientific_qualification.v1",qualification_scope:"SP4-derived, not canonical SP4 qualification",qualification_status:"qualified",lane:"cpu-fp64",structural_runtime:$runtime[0],identity_direct_oracle:$oracle[0],unequal_thickness_transfer_parity:$transfer[0],control_reciprocity_tolerance:$control_reciprocity_tolerance,coverage:{l1_self:"independent_oracle",l2_plus_minus_z:"independent_oracle",l2_unequal_thickness:"transfer_parity"}}'"'"' > "$run_root/scientific-qualification.json" || { write_status "scientific_summary_write_failed"; exit 3; }; \
      if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_root/source-snapshot.v1.json" --output "$run_root/source-snapshot-post.v1.json"; then write_status "source_drift_after_runtime"; exit 3; fi; \
      hash_inputs "$run_root/input-sha256-post.txt" || { write_status "cpu_runtime_input_hash_failed"; exit 3; }; cmp -s "$run_root/input-sha256.txt" "$run_root/input-sha256-post.txt" || { write_status "input_hash_drift_after_runtime"; exit 3; }; \
      write_qualified; echo "qualified real CPU FP64 FDM multilayer science: $run_root/scientific-qualification.json"'

# E4: Dedicated managed-container CPU FP64 L=3 Appendix-A gate.  It is kept
# separate from the L=2 A+B/A-only/B-only measurement recipe because that
# measurement contract has exactly two physical layers.
verify-fdm-multilayer-l3-runtime:
    bash -euo pipefail -c '\
      report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; \
      mkdir -p "$report_parent"; \
      run_root="$(mktemp -d "$report_parent/l3-cpu-fp64.run.XXXXXXXX")"; \
      status_file="$run_root/status.json"; \
      write_status() { printf "{\"status\":\"not_qualified\",\"lane\":\"cpu-fp64\",\"reason_code\":\"%s\"}\n" "$1" > "$status_file"; }; \
      finish() { status=$?; chmod -R a-w "$run_root" 2>/dev/null || true; exit "$status"; }; \
      trap finish EXIT INT TERM; \
      regular_script="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_regular_small.py"; \
      heterogeneous_script="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_heterogeneous_small.py"; \
      for script in "$regular_script" "$heterogeneous_script"; do test -f "$script" || { write_status "scenario_missing"; echo "not_qualified: scenario_missing:$script" >&2; exit 3; }; done; \
      just ensure-python; \
      just ensure-managed-fem-runtime || { write_status "managed_runtime_unavailable"; exit 3; }; \
      test -x "{{gpu_runtime_bin}}" && test -f "{{gpu_runtime_manifest}}" || { write_status "managed_runtime_missing"; exit 3; }; \
      python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$run_root/source-snapshot.v1.json"; \
      cp "{{gpu_runtime_manifest}}" "$run_root/managed-runtime-manifest.json"; \
      captured_source_snapshot="$(jq -er '"'"'.source_snapshot_sha256'"'"' "$run_root/source-snapshot.v1.json")" || { write_status "source_snapshot_invalid"; exit 3; }; \
      runtime_source_snapshot="$(jq -er '"'"'.build_identity.source_snapshot_sha256'"'"' "$run_root/managed-runtime-manifest.json")" || { write_status "managed_runtime_source_snapshot_missing"; exit 3; }; \
      if [ "$runtime_source_snapshot" != "$captured_source_snapshot" ]; then write_status "managed_runtime_source_snapshot_mismatch"; exit 3; fi; \
      hash_file() { sha256sum "$1" | cut -d" " -f1; }; \
      # Hash the snapshot path passed by the caller; keep JSON shape stable so pre/post cmp is meaningful. \
      write_structural_hashes() { hashes_output="$1"; source_output="$2"; snapshot_path="$3"; runtime_sha="$(hash_file "{{gpu_runtime_bin}}")"; manifest_sha="$(hash_file "{{gpu_runtime_manifest}}")"; recipe_sha="$(hash_file justfile)"; thresholds_sha="$(hash_file tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json)"; regular_sha="$(hash_file "$regular_script")"; heterogeneous_sha="$(hash_file "$heterogeneous_script")"; oracle_sha="$(hash_file scripts/verify_fdm_multilayer_independent_oracle.py)"; transfer_sha="$(hash_file scripts/verify_fdm_multilayer_transfer_parity.py)"; snapshot_file_sha="$(hash_file "$snapshot_path")"; snapshot_sha="$(jq -er '"'"'.source_snapshot_sha256'"'"' "$snapshot_path")"; dirty_sha="$(jq -er '"'"'.dirty_content_sha256 // ""'"'"' "$snapshot_path")"; head_commit="$(jq -er '"'"'.head_commit_full'"'"' "$snapshot_path")"; printf '{"schema_version":"fdm_multilayer_l3_input_hashes.v1","inputs":{"runtime_binary":{"path":"fem-gpu-host/bin/fullmag-fem-gpu","sha256":"%s"},"runtime_manifest":{"path":"fem-gpu-host/manifest.json","sha256":"%s"},"recipe":{"path":"justfile","sha256":"%s"},"thresholds":{"path":"tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json","sha256":"%s"}}}\n' "$runtime_sha" "$manifest_sha" "$recipe_sha" "$thresholds_sha" > "$hashes_output"; printf '{"schema_version":"fdm_multilayer_l3_source_hashes.v1","source":{"regular_scenario":{"path":"tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_regular_small.py","sha256":"%s"},"heterogeneous_scenario":{"path":"tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_heterogeneous_small.py","sha256":"%s"},"independent_oracle":{"path":"scripts/verify_fdm_multilayer_independent_oracle.py","sha256":"%s"},"transfer_parity":{"path":"scripts/verify_fdm_multilayer_transfer_parity.py","sha256":"%s"},"snapshot_file":{"sha256":"%s"},"source_snapshot_sha256":"%s","dirty_content_sha256":"%s","head_commit_full":"%s"}}\n' "$regular_sha" "$heterogeneous_sha" "$oracle_sha" "$transfer_sha" "$snapshot_file_sha" "$snapshot_sha" "$dirty_sha" "$head_commit" > "$source_output"; }; \
      write_structural_hashes "$run_root/input-hashes.v1.json" "$run_root/source-hashes.v1.json" "$run_root/source-snapshot.v1.json"; \
      sha256sum "{{gpu_runtime_bin}}" "{{gpu_runtime_manifest}}" "$regular_script" "$heterogeneous_script" tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json scripts/verify_fdm_multilayer_independent_oracle.py scripts/verify_fdm_multilayer_transfer_parity.py > "$run_root/input-sha256.txt"; \
      printf "%s\n" "just verify-fdm-multilayer-l3-runtime" > "$run_root/command.txt"; \
      run_case() { case_id="$1"; script="$2"; output="$run_root/$case_id/artifacts"; mkdir -p "$output"; docker compose --profile fem-gpu run --rm --no-deps -e PYTHONPATH=/workspace/packages/fullmag-py/src -e FULLMAG_PYTHON=/usr/bin/python3 -e FULLMAG_FDM_EXECUTION=cpu -e FULLMAG_FEM_EXECUTION=cpu -e FULLMAG_DISABLE_PREVIEW_3D=1 -e FULLMAG_DISABLE_CHARTS=1 fem-gpu bash -lc "cd /workspace && FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_API_PORT=0 .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu $script --backend fdm --headless --json --output-dir /workspace/$output --workspace-root /workspace/$output/workspace-history" 2>&1 | tee "$run_root/$case_id/runtime.log"; }; \
      run_case regular "$regular_script" || { write_status "cpu_runtime_failed:regular_l3"; exit 3; }; \
      run_case heterogeneous "$heterogeneous_script" || { write_status "cpu_runtime_failed:heterogeneous_l3"; exit 3; }; \
      for case_id in regular heterogeneous; do test -f "$run_root/$case_id/artifacts/metadata.json" || { write_status "runtime_artifacts_missing:$case_id"; exit 3; }; done; \
      PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_independent_oracle.py --artifact "$run_root/regular/artifacts" --output "$run_root/l3-regular-oracle.json" || { write_status "regular_oracle_failed"; exit 3; }; \
      PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_transfer_parity.py "$run_root/heterogeneous/artifacts" --max-target-cells 128 --max-energy-cells 4096 --json-output "$run_root/l3-heterogeneous-transfer.json" || { write_status "heterogeneous_transfer_failed"; exit 3; }; \
      jq -e '"'"'.qualification_status == "qualified"'"'"' "$run_root/l3-regular-oracle.json" >/dev/null || { write_status "regular_oracle_not_qualified"; exit 3; }; \
      jq -e '"'"'.qualification_status == "qualified"'"'"' "$run_root/l3-heterogeneous-transfer.json" >/dev/null || { write_status "heterogeneous_transfer_not_qualified"; exit 3; }; \
      if ! python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_root/source-snapshot.v1.json" --output "$run_root/source-snapshot-post.v1.json"; then write_status "source_drift_after_runtime"; exit 3; fi; \
      write_structural_hashes "$run_root/input-hashes-post.v1.json" "$run_root/source-hashes-post.v1.json" "$run_root/source-snapshot-post.v1.json"; \
      if ! cmp -s "$run_root/input-hashes.v1.json" "$run_root/input-hashes-post.v1.json"; then write_status "input_hash_drift_after_runtime"; exit 3; fi; \
      if ! cmp -s "$run_root/source-hashes.v1.json" "$run_root/source-hashes-post.v1.json"; then write_status "source_hash_drift_after_runtime"; exit 3; fi; \
      jq -n --slurpfile source "$run_root/source-snapshot.v1.json" --slurpfile manifest "$run_root/managed-runtime-manifest.json" --slurpfile regular "$run_root/l3-regular-oracle.json" --slurpfile heterogeneous "$run_root/l3-heterogeneous-transfer.json" --slurpfile input_hashes "$run_root/input-hashes.v1.json" --slurpfile source_hashes "$run_root/source-hashes.v1.json" --slurpfile input_hashes_post "$run_root/input-hashes-post.v1.json" --slurpfile source_hashes_post "$run_root/source-hashes-post.v1.json" '"'"'{schema_version:"fdm_multilayer_l3_managed_runtime.v1",qualification_scope:"SP4-derived, not canonical SP4 qualification",lane:{backend:"fdm",device:"cpu",precision:"double",execution_mode:"strict"},managed_container:true,source_snapshot:$source[0],managed_runtime_manifest:$manifest[0],input_hashes:$input_hashes[0],source_hashes:$source_hashes[0],post_run_hashes:{inputs:$input_hashes_post[0],source:$source_hashes_post[0]},drift_checks:{source_identity_unchanged:true,input_hashes_unchanged:true,source_hashes_unchanged:true},regular_oracle:$regular[0],heterogeneous_transfer:$heterogeneous[0]}'"'"' > "$run_root/summary.json" || { write_status "summary_write_failed"; exit 3; }; \
      printf "{\"status\":\"verified\",\"lane\":\"cpu-fp64\",\"artifact\":\"%s\",\"summary\":\"%s\"}\n" "$run_root" "$run_root/summary.json" > "$status_file"; \
      echo "validated managed-container CPU FP64 FDM multilayer L=3 artifacts: $run_root/summary.json"'

# D-07: managed native CUDA multilayer demag telemetry and parity gate. The
# surrounding staged RK remains host-authoritative; only the v2 demag refresh
# is qualified as device-resident by exact L/L/L^2 counters.
verify-fdm-multilayer-cuda-runtime lane="cuda-fp64":
    bash -euo pipefail -c '\
      lane="{{lane}}"; report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; mkdir -p "$report_parent"; run_root="$(mktemp -d "$report_parent/$lane.run.XXXXXXXX")"; status_file="$run_root/status.json"; \
      write_status() { printf "{\"status\":\"not_qualified\",\"lane\":\"%s\",\"reason_code\":\"%s\"}\n" "$lane" "$1" > "$status_file"; }; finish() { status=$?; chmod -R a-w "$run_root" 2>/dev/null || true; exit "$status"; }; trap finish EXIT INT TERM; \
      case "$lane" in cuda-fp64|cuda-fp32) ;; *) write_status "unsupported_lane"; exit 2 ;; esac; \
      scenario="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario_l3_cuda_v2_small.py"; thresholds="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/thresholds.v1.json"; verifier="scripts/verify_fdm_multilayer_cuda_parity.py"; precision_contract="scripts/fdm_multilayer_cuda_precision_contract.py"; \
      for required in "$scenario" "$thresholds" "$verifier" "$precision_contract"; do test -f "$required" || { write_status "input_missing"; exit 3; }; done; \
      just ensure-managed-fem-runtime || { write_status "managed_runtime_unavailable"; exit 3; }; test -x "{{gpu_runtime_bin}}" && test -f "{{gpu_runtime_manifest}}" || { write_status "managed_runtime_missing"; exit 3; }; \
      runtime_root="$(readlink -f "{{repo_root}}/.fullmag/runtimes/fem-gpu-host")"; test -d "$runtime_root" || { write_status "managed_runtime_missing"; exit 3; }; \
      python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$run_root/source-snapshot.v1.json"; cp "{{gpu_runtime_manifest}}" "$run_root/managed-runtime-manifest.json"; \
      captured_source_snapshot="$(jq -er ".source_snapshot_sha256" "$run_root/source-snapshot.v1.json")" || { write_status "source_snapshot_invalid"; exit 3; }; \
      runtime_source_snapshot="$(jq -er ".build_identity.source_snapshot_sha256" "$run_root/managed-runtime-manifest.json")" || { write_status "managed_runtime_source_snapshot_missing"; exit 3; }; \
      if [ "$runtime_source_snapshot" != "$captured_source_snapshot" ]; then write_status "managed_runtime_source_snapshot_mismatch"; exit 3; fi; \
      hash_runtime_inputs() { sha256sum "{{gpu_runtime_bin}}" "{{gpu_runtime_manifest}}" > "$1"; }; hash_source_inputs() { sha256sum "$scenario" "$thresholds" "$verifier" "$precision_contract" justfile > "$1"; }; \
      hash_runtime_inputs "$run_root/input-hashes.v1.txt"; hash_source_inputs "$run_root/source-hashes.v1.txt"; cp "$run_root/input-hashes.v1.txt" "$run_root/input-sha256.txt"; \
      printf "%s\n" "just verify-fdm-multilayer-cuda-runtime $lane" > "$run_root/command.txt"; printf "%s\n" "d07_telemetry_not_qualified" "reference_d07_telemetry_not_qualified" "cuda_assisted_multilayer_not_qualified" "cuda_native_multilayer_convolution_not_proven" "cuda_fallback_not_proven_absent" "reference_execution_engine_not_qualified" "reference_fallback_not_proven_absent" "reference_cuda_provenance_not_qualified" "cuda_fp64_reference_precision_not_double" "cuda_fp64_candidate_precision_not_double" "cuda_fp32_reference_precision_not_double" "cuda_fp32_candidate_precision_not_single" "cuda_identity_incomplete" "cuda_identity_invalid" "cuda_fp32_identity_mismatch" "cpu_cuda_parity_not_qualified" "managed_runtime_source_snapshot_mismatch" "source_drift_after_runtime" "input_hash_drift_after_runtime" "source_hash_drift_after_runtime" > "$run_root/failure-reason-codes.txt"; \
      docker compose --profile fem-gpu run --rm --no-deps fem-gpu nvidia-smi -L 2>&1 | tee "$run_root/device.log" || { write_status "cuda_device_unavailable"; exit 3; }; \
      run_case() { case_id="$1"; execution="$2"; precision="$3"; output="$run_root/$case_id/artifacts"; mkdir -p "$output"; docker compose --profile fem-gpu run --rm --no-deps -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" -e PYTHONPATH=/workspace/packages/fullmag-py/src -e FULLMAG_PYTHON=/usr/bin/python3 -e FULLMAG_FDM_EXECUTION="$execution" -e FULLMAG_FEM_EXECUTION=cpu -e FULLMAG_FDM_MULTILAYER_SCENARIO_PRECISION="$precision" -e FULLMAG_DISABLE_PREVIEW_3D=1 -e FULLMAG_DISABLE_CHARTS=1 fem-gpu bash -lc "cd /workspace && FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_API_PORT=0 .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu $scenario --backend fdm --headless --json --output-dir /workspace/$output --workspace-root /workspace/$output/workspace-history" 2>&1 | tee "$run_root/$case_id/runtime.log"; }; \
      if [ "$lane" = "cuda-fp64" ]; then run_case reference cpu double || { write_status "cpu_reference_runtime_failed"; exit 3; }; candidate_precision=double; else run_case reference cuda double || { write_status "cuda_fp64_reference_runtime_failed"; exit 3; }; candidate_precision=single; fi; \
      run_case candidate cuda "$candidate_precision" || { write_status "cuda_runtime_failed"; exit 3; }; \
      for case_id in reference candidate; do test -f "$run_root/$case_id/artifacts/metadata.json" || { write_status "runtime_artifacts_missing"; exit 3; }; done; \
      PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" "$verifier" --reference "$run_root/reference/artifacts" --candidate "$run_root/candidate/artifacts" --thresholds "$thresholds" --lane "$lane" --output "$run_root/parity.json" || { write_status "d07_or_cpu_cuda_parity_not_qualified"; exit 3; }; \
      if ! python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$run_root/source-snapshot.v1.json" --output "$run_root/source-snapshot-post.v1.json"; then write_status "source_drift_after_runtime"; exit 3; fi; \
      hash_runtime_inputs "$run_root/input-hashes-post.v1.txt"; hash_source_inputs "$run_root/source-hashes-post.v1.txt"; \
      if ! cmp -s "$run_root/input-hashes.v1.txt" "$run_root/input-hashes-post.v1.txt"; then write_status "input_hash_drift_after_runtime"; exit 3; fi; \
      if ! cmp -s "$run_root/source-hashes.v1.txt" "$run_root/source-hashes-post.v1.txt"; then write_status "source_hash_drift_after_runtime"; exit 3; fi; \
      if ! cmp -s "{{gpu_runtime_manifest}}" "$run_root/managed-runtime-manifest.json"; then write_status "managed_runtime_manifest_drift_after_runtime"; exit 3; fi; \
      printf "{\"status\":\"verified\",\"lane\":\"%s\",\"artifact\":\"%s\"}\n" "$lane" "$run_root/parity.json" > "$status_file"; echo "validated managed CUDA D-07 artifact: $run_root/parity.json"'

verify-fdm-multilayer-airbox-runtime lane="cpu-fp64":
    bash -euo pipefail -c '\
      lane="{{lane}}"; report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; mkdir -p "$report_parent"; report_parent="$(realpath "$report_parent")"; run_root="$(mktemp -d "$report_parent/airbox-${lane}.run.XXXXXXXX")"; status_file="$run_root/status.json"; \
      write_status() { printf "{\"status\":\"not_qualified\",\"lane\":\"%s\",\"reason_code\":\"%s\"}\n" "$lane" "$1" > "$status_file"; }; write_qualified() { printf "{\"status\":\"qualified\",\"lane\":\"%s\",\"scope_kind\":\"airbox\",\"quantity\":\"H_demag\",\"baseline\":\"%s\",\"candidate\":\"%s\",\"convergence_report\":\"%s\"}\n" "$lane" "$carrier" "$candidate" "$run_root/airbox-convergence.json" > "$status_file"; }; finish() { status=$?; if [ "$status" -ne 0 ] && [ ! -f "$status_file" ]; then write_status "airbox_runtime_unclassified_failure"; fi; chmod -R a-w "$run_root" 2>/dev/null || true; exit "$status"; }; trap finish EXIT INT TERM; \
      case "$lane" in cpu-fp64|cuda-fp64|cuda-fp32) ;; *) write_status "unsupported_lane"; echo "unsupported multilayer Airbox lane: $lane" >&2; exit 2 ;; esac; \
      lane_suffix="$(printf "%s" "$lane" | tr "[:lower:]-" "[:upper:]_")"; carrier_var="FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER_${lane_suffix}"; candidate_var="FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE_${lane_suffix}"; \
      demag_report="${FULLMAG_FDM_MULTILAYER_DEMAG_REPORT:-}"; carrier="${FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER:-}"; candidate="${FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE:-}"; if [ -z "$carrier" ]; then carrier="${!carrier_var-}"; fi; if [ -z "$candidate" ]; then candidate="${!candidate_var-}"; fi; \
      if [ -z "$demag_report" ]; then write_status "demag_report_missing"; echo "not_qualified: demag_report_missing" >&2; exit 3; fi; if [ -z "$carrier" ]; then write_status "airbox_carrier_missing"; echo "not_qualified: airbox_carrier_missing (set FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER)" >&2; exit 3; fi; if [ -z "$candidate" ]; then write_status "airbox_convergence_candidate_missing"; echo "not_qualified: airbox_convergence_candidate_missing (set FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE)" >&2; exit 3; fi; \
      source_snapshot="$demag_report/source-snapshot.v1.json"; demag_status="$demag_report/status.json"; \
      case "$lane" in \
        cpu-fp64) runtime_json="$demag_report/runtime.json"; scientific_report="$demag_report/scientific-qualification.json"; qualification_report="$scientific_report"; for required in "$runtime_json" "$source_snapshot" "$scientific_report" "$demag_status"; do if [ ! -f "$required" ]; then write_status "demag_report_artifact_missing"; echo "not_qualified: demag_report_artifact_missing:$required" >&2; exit 3; fi; done; jq -e '"'"'.status == "qualified" and .lane == "cpu-fp64"'"'"' "$demag_status" >/dev/null || { write_status "demag_report_not_qualified"; exit 3; }; jq -e '"'"'.qualification_status == "qualified" and .lane == "cpu-fp64"'"'"' "$scientific_report" >/dev/null || { write_status "demag_science_not_qualified"; exit 3; }; verifier_script="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/runtime_verify.py"; PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" "{{repo_python}}" -m tests.standard_problems.mumag.sp4.fdm.multilayer_convolution.runtime_verify "$runtime_json" --artifact-only --source-snapshot "$source_snapshot" > "$run_root/runtime-verification.json" || { write_status "runtime_verifier_failed"; exit 3; }; expected_engine="cpu_reference_multilayer"; expected_precision="double" ;; \
        cuda-fp64|cuda-fp32) runtime_json="$demag_report/candidate/artifacts/metadata.json"; parity_report="$demag_report/parity.json"; qualification_report="$parity_report"; for required in "$runtime_json" "$source_snapshot" "$parity_report" "$demag_status"; do if [ ! -f "$required" ]; then write_status "demag_report_artifact_missing"; echo "not_qualified: demag_report_artifact_missing:$required" >&2; exit 3; fi; done; jq -e --arg lane "$lane" '"'"'.status == "verified" and .lane == $lane'"'"' "$demag_status" >/dev/null || { write_status "demag_report_not_qualified"; exit 3; }; jq -e --arg lane "$lane" '"'"'.status == "qualified" and .lane == $lane'"'"' "$parity_report" >/dev/null || { write_status "cuda_parity_not_qualified"; exit 3; }; expected_precision="double"; if [ "$lane" = "cuda-fp32" ]; then expected_precision="single"; fi; jq -e --arg precision "$expected_precision" '"'"'.execution_provenance.execution_engine == "cuda_native_multilayer_convolution" and .execution_provenance.precision == $precision and .execution_provenance.fallback_reason == null'"'"' "$runtime_json" >/dev/null || { write_status "cuda_runtime_identity_not_qualified"; exit 3; }; jq '"'"'{build_identity,execution_provenance}'"'"' "$runtime_json" > "$run_root/runtime-verification.json" || { write_status "cuda_runtime_identity_not_qualified"; exit 3; }; expected_engine="cuda_native_multilayer_convolution" ;; \
      esac; \
      resolve_manifest() { carrier_path="$1"; if [ -d "$carrier_path" ]; then printf "%s" "$carrier_path/manifest.json"; else printf "%s" "$carrier_path"; fi; }; carrier_manifest="$(resolve_manifest "$carrier")"; candidate_manifest="$(resolve_manifest "$candidate")"; for manifest in "$carrier_manifest" "$candidate_manifest"; do if [ ! -f "$manifest" ]; then write_status "airbox_carrier_missing"; exit 3; fi; done; carrier_field="$(realpath -e "$(dirname "$carrier_manifest")/$(jq -er '"'"'.field_artifact'"'"' "$carrier_manifest")")" || { write_status "airbox_carrier_field_artifact_missing"; exit 3; }; candidate_field="$(realpath -e "$(dirname "$candidate_manifest")/$(jq -er '"'"'.field_artifact'"'"' "$candidate_manifest")")" || { write_status "airbox_candidate_field_artifact_missing"; exit 3; }; \
      hash_inputs() { sha256sum "$runtime_json" "$source_snapshot" "$demag_status" "$qualification_report" "$carrier_manifest" "$carrier_field" "$candidate_manifest" "$candidate_field" tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/runtime_verify.py scripts/capture_source_snapshot_identity.py scripts/verify_fdm_multilayer_airbox_carrier.py scripts/verify_fdm_multilayer_airbox_convergence.py justfile > "$1"; }; hash_inputs "$run_root/input-sha256.txt" || { write_status "airbox_input_hash_failed"; exit 3; }; \
      if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$source_snapshot" --output "$run_root/source-snapshot-pre.v1.json"; then write_status "airbox_source_identity_mismatch"; exit 3; fi; \
      jq -n --arg lane "$lane" --arg engine "$expected_engine" --arg precision "$expected_precision" --slurpfile runtime "$run_root/runtime-verification.json" '"'"'{schema_version:"fdm_multilayer_airbox_source_runtime.v1",validation_status:"passed",lane:$lane,execution_engine:$engine,precision:$precision,runtime:$runtime[0]}'"'"' > "$run_root/source-runtime-verification.json" || { write_status "airbox_runtime_summary_failed"; exit 3; }; \
      echo "required carrier scope_kind=airbox quantity=H_demag"; \
      verify_carrier() { role="$1"; carrier_path="$2"; report="$3"; log="$4"; if ! PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_airbox_carrier.py "$carrier_path" --runtime-json "$runtime_json" --output "$report" > "$log" 2>&1; then if rg -q "airbox_report_carrier_build_identity_mismatch" "$log"; then reason="airbox_report_carrier_build_identity_mismatch"; elif rg -q "airbox_(carrier|report)_build_identity_missing" "$log"; then reason="airbox_report_carrier_build_identity_missing"; else reason="airbox_${role}_invalid"; fi; write_status "$reason"; cat "$log" >&2; return 3; fi; }; \
      verify_carrier "carrier" "$carrier" "$run_root/airbox-carrier-verification.json" "$run_root/airbox-carrier-verifier.log" || exit 3; \
      verify_carrier "candidate" "$candidate" "$run_root/airbox-candidate-verification.json" "$run_root/airbox-candidate-verifier.log" || exit 3; \
      for report in "$run_root/airbox-carrier-verification.json" "$run_root/airbox-candidate-verification.json"; do jq -e --arg engine "$expected_engine" --arg precision "$expected_precision" '"'"'.source_runtime_identity.execution_engine == $engine and .source_runtime_identity.precision == $precision and .report_build_identity_validation_status == "passed"'"'"' "$report" >/dev/null || { write_status "airbox_carrier_lane_mismatch"; exit 3; }; done; \
      if ! PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" "{{repo_python}}" scripts/verify_fdm_multilayer_airbox_convergence.py "$carrier" "$candidate" --output "$run_root/airbox-convergence.json" > "$run_root/airbox-convergence.log" 2>&1; then write_status "airbox_convergence_not_qualified"; cat "$run_root/airbox-convergence.log" >&2; exit 3; fi; \
      jq -e '"'"'.qualification_status == "qualified"'"'"' "$run_root/airbox-convergence.json" >/dev/null || { write_status "airbox_convergence_not_qualified"; exit 3; }; \
      if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$source_snapshot" --output "$run_root/source-snapshot-post.v1.json"; then write_status "source_drift_after_airbox_validation"; exit 3; fi; \
      hash_inputs "$run_root/input-sha256-post.txt" || { write_status "airbox_input_hash_failed"; exit 3; }; cmp -s "$run_root/input-sha256.txt" "$run_root/input-sha256-post.txt" || { write_status "airbox_input_hash_drift_after_validation"; exit 3; }; \
      write_qualified; echo "qualified runtime-origin Airbox H_demag convergence: $run_root/airbox-convergence.json"'

verify-fdm-multilayer-demag-production:
    bash -euo pipefail -c '\
      report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; mkdir -p "$report_parent"; report_parent="$(realpath "$report_parent")"; run_root="$(mktemp -d "$report_parent/production.run.XXXXXXXX")"; status_file="$run_root/status.json"; child_report_root="$run_root/children"; mkdir -p "$child_report_root"; \
      write_status() { printf "{\"status\":\"not_qualified\",\"reason_code\":\"%s\"}\n" "$1" > "$status_file"; }; write_bounded_status() { printf "{\"status\":\"not_qualified\",\"bounded_validation_status\":\"passed\",\"reason_code\":\"phase_e_production_matrix_incomplete\",\"summary\":\"%s\"}\n" "$run_root/production-summary.json" > "$status_file"; }; finish() { status=$?; if [ "$status" -ne 0 ] && [ ! -f "$status_file" ]; then write_status "production_unclassified_failure"; fi; chmod -R a-w "$run_root" 2>/dev/null || true; exit "$status"; }; trap finish EXIT INT TERM; \
      if [ ! -x "{{gpu_runtime_bin}}" ] || [ ! -f "{{gpu_runtime_manifest}}" ]; then write_status "cuda_managed_artifact_missing"; echo "not_qualified: cuda_managed_artifact_missing" >&2; exit 3; fi; \
      cpu_carrier="${FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER_CPU_FP64:-${FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER:-}}"; cpu_candidate="${FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE_CPU_FP64:-${FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE:-}}"; cuda_fp64_carrier="${FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER_CUDA_FP64:-}"; cuda_fp64_candidate="${FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE_CUDA_FP64:-}"; cuda_fp32_carrier="${FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER_CUDA_FP32:-}"; cuda_fp32_candidate="${FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE_CUDA_FP32:-}"; \
      for binding in cpu_carrier cpu_candidate cuda_fp64_carrier cuda_fp64_candidate cuda_fp32_carrier cuda_fp32_candidate; do if [ -z "${!binding}" ]; then write_status "airbox_lane_carrier_missing:$binding"; echo "not_qualified: airbox_lane_carrier_missing:$binding" >&2; exit 3; fi; done; \
      find_single_report() { pattern="$1"; mapfile -t matches < <(find "$child_report_root" -mindepth 1 -maxdepth 1 -type d -name "$pattern" -print); if [ "${#matches[@]}" -ne 1 ]; then return 1; fi; printf "%s" "${matches[0]}"; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" just verify-fdm-multilayer-demag-runtime cpu-fp64 || { write_status "cpu_fp64_demag_not_qualified"; exit 3; }; cpu_demag_report="$(find_single_report '"'"'demag-cpu-fp64.run.*'"'"')" || { write_status "cpu_fp64_demag_report_ambiguous"; exit 3; }; \
      jq -e '"'"'.status == "qualified" and .lane == "cpu-fp64"'"'"' "$cpu_demag_report/status.json" >/dev/null || { write_status "cpu_fp64_demag_not_qualified"; exit 3; }; jq -e '"'"'.qualification_status == "qualified" and .lane == "cpu-fp64"'"'"' "$cpu_demag_report/scientific-qualification.json" >/dev/null || { write_status "cpu_fp64_science_not_qualified"; exit 3; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" FULLMAG_FDM_MULTILAYER_DEMAG_REPORT="$cpu_demag_report" FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER="$cpu_carrier" FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE="$cpu_candidate" just verify-fdm-multilayer-airbox-runtime cpu-fp64 || { write_status "cpu_fp64_airbox_not_qualified"; exit 3; }; cpu_airbox_report="$(find_single_report '"'"'airbox-cpu-fp64.run.*'"'"')" || { write_status "cpu_fp64_airbox_report_ambiguous"; exit 3; }; jq -e '"'"'.status == "qualified" and .lane == "cpu-fp64"'"'"' "$cpu_airbox_report/status.json" >/dev/null || { write_status "cpu_fp64_airbox_not_qualified"; exit 3; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" just verify-fdm-multilayer-cuda-runtime cuda-fp64 || { write_status "cuda_fp64_not_qualified"; exit 3; }; cuda_fp64_report="$(find_single_report '"'"'cuda-fp64.run.*'"'"')" || { write_status "cuda_fp64_report_ambiguous"; exit 3; }; jq -e '"'"'.status == "verified" and .lane == "cuda-fp64"'"'"' "$cuda_fp64_report/status.json" >/dev/null || { write_status "cuda_fp64_not_qualified"; exit 3; }; jq -e '"'"'.status == "qualified" and .lane == "cuda-fp64"'"'"' "$cuda_fp64_report/parity.json" >/dev/null || { write_status "cuda_fp64_parity_not_qualified"; exit 3; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" FULLMAG_FDM_MULTILAYER_DEMAG_REPORT="$cuda_fp64_report" FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER="$cuda_fp64_carrier" FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE="$cuda_fp64_candidate" just verify-fdm-multilayer-airbox-runtime cuda-fp64 || { write_status "cuda_fp64_airbox_not_qualified"; exit 3; }; cuda_fp64_airbox_report="$(find_single_report '"'"'airbox-cuda-fp64.run.*'"'"')" || { write_status "cuda_fp64_airbox_report_ambiguous"; exit 3; }; jq -e '"'"'.status == "qualified" and .lane == "cuda-fp64"'"'"' "$cuda_fp64_airbox_report/status.json" >/dev/null || { write_status "cuda_fp64_airbox_not_qualified"; exit 3; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" just verify-fdm-multilayer-cuda-runtime cuda-fp32 || { write_status "cuda_fp32_not_qualified"; exit 3; }; cuda_fp32_report="$(find_single_report '"'"'cuda-fp32.run.*'"'"')" || { write_status "cuda_fp32_report_ambiguous"; exit 3; }; jq -e '"'"'.status == "verified" and .lane == "cuda-fp32"'"'"' "$cuda_fp32_report/status.json" >/dev/null || { write_status "cuda_fp32_not_qualified"; exit 3; }; jq -e '"'"'.status == "qualified" and .lane == "cuda-fp32"'"'"' "$cuda_fp32_report/parity.json" >/dev/null || { write_status "cuda_fp32_parity_not_qualified"; exit 3; }; \
      FULLMAG_FDM_MULTILAYER_REPORT_ROOT="$child_report_root" FULLMAG_FDM_MULTILAYER_DEMAG_REPORT="$cuda_fp32_report" FULLMAG_FDM_MULTILAYER_AIRBOX_CARRIER="$cuda_fp32_carrier" FULLMAG_FDM_MULTILAYER_AIRBOX_CANDIDATE="$cuda_fp32_candidate" just verify-fdm-multilayer-airbox-runtime cuda-fp32 || { write_status "cuda_fp32_airbox_not_qualified"; exit 3; }; cuda_fp32_airbox_report="$(find_single_report '"'"'airbox-cuda-fp32.run.*'"'"')" || { write_status "cuda_fp32_airbox_report_ambiguous"; exit 3; }; jq -e '"'"'.status == "qualified" and .lane == "cuda-fp32"'"'"' "$cuda_fp32_airbox_report/status.json" >/dev/null || { write_status "cuda_fp32_airbox_not_qualified"; exit 3; }; \
      cpu_source="$(jq -er '"'"'.source_snapshot_sha256'"'"' "$cpu_demag_report/source-snapshot.v1.json")"; cuda_fp64_source="$(jq -er '"'"'.source_snapshot_sha256'"'"' "$cuda_fp64_report/source-snapshot.v1.json")"; cuda_fp32_source="$(jq -er '"'"'.source_snapshot_sha256'"'"' "$cuda_fp32_report/source-snapshot.v1.json")"; if [ "$cpu_source" != "$cuda_fp64_source" ] || [ "$cpu_source" != "$cuda_fp32_source" ]; then write_status "lane_source_identity_mismatch"; exit 3; fi; \
      jq -n --arg source_snapshot_sha256 "$cpu_source" --arg cpu_demag "$cpu_demag_report" --arg cpu_airbox "$cpu_airbox_report" --arg cuda_fp64 "$cuda_fp64_report" --arg cuda_fp64_airbox "$cuda_fp64_airbox_report" --arg cuda_fp32 "$cuda_fp32_report" --arg cuda_fp32_airbox "$cuda_fp32_airbox_report" '"'"'{schema_version:"fdm_multilayer_demag_production.v1",qualification_status:"not_qualified",bounded_validation_status:"passed",reason_code:"phase_e_production_matrix_incomplete",qualification_scope:"SP4-derived bounded validation; not canonical SP4 or production qualification",source_snapshot_sha256:$source_snapshot_sha256,lanes:{cpu_fp64:{demag_report:$cpu_demag,airbox_report:$cpu_airbox},cuda_fp64:{demag_report:$cuda_fp64,airbox_report:$cuda_fp64_airbox},cuda_fp32:{demag_report:$cuda_fp32,airbox_report:$cuda_fp32_airbox}},missing_production_coverage:["managed CUDA FP64 L=1,2,4,8 identity/push_pull matrix","managed CUDA +/-Z shift, unequal thickness, and XY-offset matrix","separate CUDA FP32 qualification matrix beyond one bounded case","WebGL 24-native-plus-4-Airbox lifecycle/performance matrix","L=1,2,4,8,16 cold/warm/FFT/pair/transfer/peak-memory benchmark"]}'"'"' > "$run_root/production-summary.json" || { write_status "production_summary_write_failed"; exit 3; }; \
      write_bounded_status; echo "not_qualified: bounded multilayer validation passed, but phase E production matrix is incomplete ($run_root/production-summary.json)" >&2; exit 3'

# Managed FEM CPU graph-realization gate.  The native MFEM runtime is built in
# the managed fem-gpu image, while the fixture requests the CPU FEM lane and
# verifies concrete element-marker provenance in the public artifact.
verify-fem-physics-graph-runtime:
    docker compose --profile fem-gpu run --rm fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:$${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-physics-graph-runtime CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --features fem-gpu --test physics_graph_runtime -- --nocapture'

# Cross-layer authoring parity only.  This gate intentionally does not promote
# any FEM/FDM, GPU, or external-solver capability.
verify-spin-transport-authoring-parameter-parity:
    PYTHONPATH=packages/fullmag-py/src python3 scripts/verify_spin_transport_authoring_parameter_parity.py

verify-fdm-prescribed-sot-native-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fdm-prescribed-sot && cargo_target=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-prescribed-sot && cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && CMAKE_BUILD_PARALLEL_LEVEL=1 cmake --build "$build_dir" --target prescribed_sot_contract prescribed_sot_cuda_runtime fullmag_fdm && "$build_dir/backends/fdm/prescribed_sot_contract" && LD_LIBRARY_PATH="$build_dir/backends/fdm:${LD_LIBRARY_PATH:-}" "$build_dir/backends/fdm/prescribed_sot_cuda_runtime" && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_TARGET_DIR="$cargo_target" cargo +nightly test -p fullmag-runner --features cuda --lib native_fdm_prescribed_sot -- --nocapture'

verify-fdm-oersted-native-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fdm-oersted && cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && CMAKE_BUILD_PARALLEL_LEVEL=1 cmake --build "$build_dir" --target oersted_cuda_runtime && LD_LIBRARY_PATH="$build_dir/backends/fdm:${LD_LIBRARY_PATH:-}" "$build_dir/backends/fdm/oersted_cuda_runtime"'

verify-boris-nf-interface:
    bash -euo pipefail -c '\
      build_root="${FULLMAG_BORIS_BUILD_ROOT:-/zfn2/mateuszz/git/fullmag/boris-build/source}"; \
      report_root="${FULLMAG_BORIS_SHE_REPORT_ROOT:-/zfn2/mateuszz/git/fullmag/boris-build/reports/boris-nf-interface}"; \
      resolutions="${FULLMAG_BORIS_SHE_RESOLUTIONS:-coarse medium fine}"; \
      image="${FULLMAG_BORIS_IMAGE:-nvidia/cuda@sha256:94fd755736cb58979173d491504f0b573247b1745250249415b07fefc738e41f}"; \
      runtime_container="${FULLMAG_BORIS_RUNTIME_CONTAINER:-}"; \
      case "$build_root" in /zfn2/mateuszz/git/fullmag/*) ;; *) echo "BORIS build root must be below /zfn2/mateuszz/git/fullmag" >&2; exit 2 ;; esac; \
      case "$report_root" in /zfn2/mateuszz/git/fullmag/*) ;; *) echo "BORIS report root must be below /zfn2/mateuszz/git/fullmag" >&2; exit 2 ;; esac; \
      test -x "$build_root/BorisLin"; \
      test -f "$build_root/source_manifest.json" || test -f "$build_root/source-manifest.json"; \
      mkdir -p "$report_root"; \
      for resolution in $resolutions; do \
        run_dir="$report_root/$resolution"; \
        if [ -e "$run_dir" ] && [ -n "$(find "$run_dir" -mindepth 1 -maxdepth 1 -print -quit)" ]; then echo "BORIS report directory is non-empty: $run_dir" >&2; exit 3; fi; \
        args=(scripts/run_boris_nf_interface.py --build-root "$build_root" --output-dir "$run_dir" --device "${FULLMAG_BORIS_DEVICE:-cpu}" --resolution "$resolution" --image-digest "$image" --timeout-s "${FULLMAG_BORIS_TIMEOUT_S:-180}"); \
        if [ -n "$runtime_container" ]; then args+=(--runtime-container "$runtime_container"); fi; \
        PYTHONPATH=scripts python3 "${args[@]}"; \
        PYTHONPATH=scripts python3 scripts/verify_boris_nf_interface.py "$run_dir" --output "$run_dir/validation-rerun.json"; \
      done'

# Windows-only: observe managed CPU references; never build or start BORIS.
# Both Fullmag tolerances reuse each fixed BORIS reference, not a BORIS sweep.
[windows]
verify-boris-fullmag-she-nf-windows coarse_runtime medium_runtime fine_runtime fullmag fullmag_sha256 report_root native_sha256="":
    @PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" {{storage_python}} "{{repo_root}}/scripts/run_boris_fullmag_she_nf_matrix.py" --repo-root {{quote(repo_root)}} --boris-runtime-coarse {{quote(coarse_runtime)}} --boris-runtime-medium {{quote(medium_runtime)}} --boris-runtime-fine {{quote(fine_runtime)}} --fullmag {{quote(fullmag)}} --fullmag-sha256 {{quote(fullmag_sha256)}} --report-root {{quote(report_root)}} {{if native_sha256 == "" { "" } else { "--fullmag-native-sha256 " + quote(native_sha256) } }}

verify-fdm-zhang-li-native-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fdm-zhangli && cargo_target=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-zhangli && cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && CMAKE_BUILD_PARALLEL_LEVEL=1 cmake --build "$build_dir" --target fullmag_fdm stt_pbc_contract && "$build_dir/backends/fdm/stt_pbc_contract" && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_TARGET_DIR="$cargo_target" cargo +nightly test -p fullmag-runner --features cuda --lib native_fdm_mumax3_zhang_li_matches_cpu_reference_for_one_masked_step_when_cuda_is_available -- --nocapture'

# Artifact qualification is intentionally separate from the one-step operator
# contract above. It fails unless both full CPU/CUDA parity and the external
# MuMax3 mean-magnetization tolerance pass for the canonical 1 ns workload.
verify-fdm-sp5-validator:
    PYTHONDONTWRITEBYTECODE=1 python3 -m unittest \
      scripts.test_validate_fdm_sp5_runtime \
      scripts.test_compare_fdm_sp5_mumax_fields \
      scripts.test_compare_fdm_sp5_mumax_effective_fields -v

verify-fdm-sp5-artifacts cpu_run gpu_run output:
    python3 scripts/validate_fdm_sp5_runtime.py \
      --cpu "{{cpu_run}}" \
      --gpu "{{gpu_run}}" \
      --output "{{output}}"

verify-fdm-sp5-converged-demag-artifacts cpu_run gpu_run reference_ovf output:
    python3 scripts/validate_fdm_sp5_runtime.py \
      --cpu "{{cpu_run}}" \
      --gpu "{{gpu_run}}" \
      --converged-reference-ovf "{{reference_ovf}}" \
      --qualification-reference converged_demag \
      --converged-reference-tolerance 1e-4 \
      --output "{{output}}"

# MuMax3 is an external common-limit comparator only: it receives the
# Fullmag-exported torque-equivalent field and is never a solved-current oracle.
# The recipe generates the MuMax manifest from the completed output before
# publishing the report; an optional prior manifest is checked only as an
# identity expectation and never substitutes for the fresh run.
verify-fdm-gpu-racetrack-mumax-common-limit:
    bash -euo pipefail -c '\
      source_digest="$(git rev-parse HEAD)"; \
      report_root="/zfn2/mateuszz/git/fullmag/reports/fdm-gpu-racetrack-mumax/$source_digest"; \
      durable_build="/mnt/fullmag-zfn2-native/fdm-gpu-racetrack-mumax"; \
      fullmag_input="${FULLMAG_RACETRACK_COMMON_LIMIT_INPUT:-}"; \
      mumax_input="${MUMAX_RACETRACK_COMMON_LIMIT_INPUT:-}"; \
      relaxed_ovf="${FULLMAG_RACETRACK_RELAXED_OVF:-}"; \
      torque_ovf="${FULLMAG_RACETRACK_TORQUE_EQUIVALENT_OVF:-}"; \
      torque_snapshot="${FULLMAG_RACETRACK_TORQUE_SNAPSHOT:-}"; \
      torque_export="${FULLMAG_RACETRACK_TORQUE_EXPORT_MANIFEST:-}"; \
      for required in "$fullmag_input" "$relaxed_ovf"; do \
        if [ -z "$required" ] || [ ! -f "$required" ]; then echo "missing required common-limit input manifest or OVF" >&2; exit 2; fi; \
      done; \
      if [ -e "$report_root/racetrack_mumax_common_limit_v2.json" ]; then echo "refusing to overwrite existing report: $report_root" >&2; exit 3; fi; \
      mkdir -p "$report_root" "$durable_build"; \
      work_dir="$(mktemp -d "$durable_build/run.XXXXXXXX")"; \
      cleanup() { rm -rf "$work_dir"; }; trap cleanup EXIT INT TERM; \
      if [ -n "$torque_snapshot" ]; then \
        if [ ! -f "$torque_snapshot" ]; then echo "Fullmag torque snapshot is missing" >&2; exit 2; fi; \
        torque_ovf="$work_dir/fullmag_transport_torque_common_limit_field.ovf"; \
        torque_export="$work_dir/fullmag_transport_torque_mumax_export.v1.json"; \
        python3 scripts/export_fullmag_transport_torque_for_mumax.py --input "$torque_snapshot" --output-ovf "$torque_ovf" --output-manifest "$torque_export"; \
      fi; \
      if [ -z "$torque_ovf" ] || [ ! -f "$torque_ovf" ] || [ -z "$torque_export" ] || [ ! -f "$torque_export" ]; then \
        echo "supply FULLMAG_RACETRACK_TORQUE_SNAPSHOT or both an exported B_eq OVF and its export manifest" >&2; exit 2; \
      fi; \
      expected_export_b="$(python3 -c "import json; print(json.load(open(\"$fullmag_input\"))[\"torque_export\"][\"equivalent_field\"][\"field_digest_sha256\"])" 2>/dev/null || true)"; \
      actual_export_b="$(python3 -c "import json; print(json.load(open(\"$torque_export\"))[\"equivalent_field\"][\"field_digest_sha256\"])" 2>/dev/null || true)"; \
      expected_export_ovf="$(python3 -c "import json; print(json.load(open(\"$torque_export\"))[\"equivalent_field\"][\"ovf_sha256\"])" 2>/dev/null || true)"; \
      actual_export_ovf="$(sha256sum "$torque_ovf" | awk '\''{print $1}'\'')"; \
      if [ -z "$expected_export_b" ] || [ "$expected_export_b" != "$actual_export_b" ] || [ -z "$expected_export_ovf" ] || [ "$expected_export_ovf" != "$actual_export_ovf" ]; then \
        echo "Fullmag common-limit manifest, B_eq export manifest, and OVF digest do not form one identity" >&2; exit 4; \
      fi; \
      cp tests/standard_problems/transport/racetrack_m1_v1/mumax/common_limit.mx3 "$work_dir/common_limit.mx3"; \
      cp "$relaxed_ovf" "$work_dir/relaxed_zero_current.ovf"; \
      cp "$torque_ovf" "$work_dir/fullmag_transport_torque_common_limit_field.ovf"; \
      cp "$fullmag_input" "$report_root/fullmag-input.json"; \
      if [ -n "${MUMAX3_BIN:-}" ] && [ -x "$MUMAX3_BIN" ]; then \
        sha256sum "$MUMAX3_BIN" | awk '\''{print $1}'\'' > "$work_dir/mumax3.sha256"; \
        (cd "$work_dir" && "$MUMAX3_BIN" common_limit.mx3) 2>&1 | tee "$report_root/mumax-runtime.log"; \
      elif [ -n "${MUMAX3_CONTAINER_IMAGE:-}" ]; then \
        docker run --rm -v "$work_dir:/work" -w /work "$MUMAX3_CONTAINER_IMAGE" sh -lc '\''sha256sum "$(command -v mumax3)" | awk "{print \$1}" > /work/mumax3.sha256; exec mumax3 common_limit.mx3'\'' 2>&1 | tee "$report_root/mumax-runtime.log"; \
      else \
        echo "no MuMax3 executable or container image supplied; common-limit comparison is not qualified" >&2; exit 5; \
      fi; \
      actual_binary="$(tr -d "\\n" < "$work_dir/mumax3.sha256")"; \
      result_ovf="$(find "$work_dir/common_limit.out" -maxdepth 1 -name 'm*.ovf' -type f -print | sort | tail -n 1)"; \
      table_file="$work_dir/common_limit.out/table.txt"; \
      if [ -z "$result_ovf" ] || [ ! -f "$result_ovf" ] || [ ! -f "$table_file" ]; then echo "MuMax did not produce the final magnetization OVF and autosaved table" >&2; exit 7; fi; \
      python3 scripts/parse_mumax_common_limit.py "$work_dir/common_limit.out" \
        --torque-export "$torque_export" \
        --binary-digest "$actual_binary" \
        --input-script "$work_dir/common_limit.mx3" \
        --fixed-timestep-s 5e-14 \
        --sample-interval-s 5e-12 \
        --duration-s 2e-9 \
        --alpha 0.3 \
        --gamma-rad-s-t 1.76085963023e11 \
        --demag-policy literal \
        --sampling-mode explicit_steps \
        --output "$work_dir/mumax-input.generated.json" >/dev/null; \
      if [ -n "$mumax_input" ]; then \
        python3 -c "import json,sys; expected=json.load(open(sys.argv[1], encoding='utf-8'))['mumax']; actual=json.load(open(sys.argv[2], encoding='utf-8'))['mumax']; keys=('binary_digest_sha256','input_script_digest_sha256','table_digest_sha256','output_ovf_digest_sha256'); assert all(expected.get(key)==actual.get(key) for key in keys), 'supplied MuMax manifest does not match the fresh run'" "$mumax_input" "$work_dir/mumax-input.generated.json"; \
        cp "$mumax_input" "$report_root/mumax-input.expected.json"; \
      fi; \
      cp "$work_dir/mumax-input.generated.json" "$report_root/mumax-input.json"; \
      cp "$result_ovf" "$report_root/m_final.ovf"; \
      cp "$table_file" "$report_root/mumax-table.txt"; \
      cp "$torque_export" "$report_root/fullmag_transport_torque_mumax_export.v1.json"; \
      python3 scripts/compare_fdm_racetrack_mumax.py --fullmag "$report_root/fullmag-input.json" --mumax "$report_root/mumax-input.json" --output "$report_root/racetrack_mumax_common_limit_v2.json"; \
      sha256sum "$report_root"/* | tee "$report_root/SHA256SUMS.txt"'

# Build the Hall observable only from a persisted accepted FDM m.zarr series.
# This is deliberately an explicit post-run step: it never invents a time
# series when the runtime did not publish one and it keeps the provisional
# uncertainty model visible in the artifact producer metadata.
build-fdm-racetrack-hall-artifact stage_dir output="":
    bash -euo pipefail -c '\
      if [ -n "{{output}}" ]; then \
        PYTHONPATH=. python3 scripts/build_skyrmion_hall_artifact.py "{{stage_dir}}" --output "{{output}}"; \
      else \
        PYTHONPATH=. python3 scripts/build_skyrmion_hall_artifact.py "{{stage_dir}}"; \
      fi'

verify-fdm-racetrack-hall-artifact stage_dir:
    bash -euo pipefail -c '\
      artifact="$(mktemp /dev/shm/fullmag-hall-artifact.XXXXXXXX.json)"; \
      cleanup() { rm -f "$artifact"; }; \
      trap cleanup EXIT INT TERM; \
      PYTHONPATH=. python3 scripts/build_skyrmion_hall_artifact.py "{{stage_dir}}" --output "$artifact"; \
      PYTHONPATH=. python3 scripts/validate_skyrmion_hall_angle.py "$artifact"; \
      python3 -c "import json; a=json.load(open(\"$artifact\", encoding=\"utf-8\")); print(json.dumps(a[\"hall_angle\"], sort_keys=True))"'

verify-fdm-slonczewski-native-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fdm-slonczewski && cargo_target=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-slonczewski && cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && CMAKE_BUILD_PARALLEL_LEVEL=1 cmake --build "$build_dir" --target fullmag_fdm && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_TARGET_DIR="$cargo_target" cargo +nightly test -p fullmag-runner --features cuda --lib native_fdm_canonical_slonczewski_ -- --nocapture'

verify-fem-relaxation-source-contract:
    bash scripts/verify_fem_mesh_hot_loop_source_contract.sh
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_relaxation_source_contract fem_relaxation_energy_derivative_contract fem_stage_completion_contract fem_rk_explicit_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_source_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_energy_derivative_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_stage_completion_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_rk_explicit_contract'

verify-fem-relaxation-policy-provenance-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu relaxation::provenance --lib -- --nocapture'

verify-fdm-relaxation-physics-qualification:
    just verify-fdm-relaxation-qualification-release

verify-fdm-relaxation-qualification-smoke:
    just ensure-python
    PYTHONDONTWRITEBYTECODE=1 "{{repo_python}}" -m pytest -q scripts/test_validate_fdm_relaxation_qualification.py
    bash -euo pipefail -c 'timeout_s="${FULLMAG_FDM_RELAXATION_SMOKE_TIMEOUT_S:-180}"; case "$timeout_s" in ""|*[!0-9]*) echo "FULLMAG_FDM_RELAXATION_SMOKE_TIMEOUT_S must be an integer" >&2; exit 2;; esac; if [ "$timeout_s" -gt 180 ]; then echo "FULLMAG_FDM_RELAXATION_SMOKE_TIMEOUT_S exceeds the 180 s hard limit" >&2; exit 2; fi; exec timeout --foreground "${timeout_s}s" bash -lc "CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-relaxation-qualification-smoke CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --test physics_validation fdm_relaxation::uniform_field_alignment -- --ignored --nocapture"'

verify-fdm-relaxation-qualification-release:
    just verify-fdm-relaxation-qualification-smoke
    bash -euo pipefail -c 'timeout_s="${FULLMAG_FDM_RELAXATION_RELEASE_TIMEOUT_S:-900}"; case "$timeout_s" in ""|*[!0-9]*) echo "FULLMAG_FDM_RELAXATION_RELEASE_TIMEOUT_S must be an integer" >&2; exit 2;; esac; if [ "$timeout_s" -gt 900 ]; then echo "FULLMAG_FDM_RELAXATION_RELEASE_TIMEOUT_S exceeds the 900 s hard limit" >&2; exit 2; fi; exec timeout --foreground "${timeout_s}s" bash -lc "CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-relaxation-qualification-release CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --test physics_validation fdm_relaxation:: -- --ignored --nocapture"'
    just ensure-python
    FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 just build target=fullmag cpu_only=1
    FULLMAG_RELAXATION_TIMEOUT_S="${FULLMAG_FDM_RELAXATION_CASE_TIMEOUT_S:-900}" \
    "{{repo_python}}" scripts/run_relaxation_qualification_lane.py \
      --lane fdm_cpu_reference \
      --repo-root "{{repo_root}}" \
      --artifact-root "${FULLMAG_RELAXATION_ARTIFACT_ROOT:-.fullmag/reports/relaxation-qualification}" \
      --executable "{{local_bin}}/fullmag"

verify-fdm-relaxation-qualification-cuda-release:
    just ensure-python
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm --no-deps \
      -e FULLMAG_RELAXATION_TIMEOUT_S="${FULLMAG_FDM_RELAXATION_CASE_TIMEOUT_S:-900}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; python3 scripts/run_relaxation_qualification_lane.py --lane fdm_gpu_production --repo-root /workspace --artifact-root "${FULLMAG_RELAXATION_ARTIFACT_ROOT:-.fullmag/reports/relaxation-qualification}" --executable /workspace/.fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu --managed-runtime-manifest /workspace/.fullmag/runtimes/fem-gpu-host/manifest.json'

verify-fem-relaxation-qualification-release:
    just ensure-managed-fem-runtime
    just verify-fem-relaxation-source-contract
    docker compose --profile fem-gpu run --rm --no-deps \
      -e FULLMAG_RELAXATION_TIMEOUT_S="${FULLMAG_FEM_RELAXATION_CASE_TIMEOUT_S:-900}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; python3 scripts/run_relaxation_qualification_lane.py --lane fem_cpu_public --repo-root /workspace --artifact-root "${FULLMAG_RELAXATION_ARTIFACT_ROOT:-.fullmag/reports/relaxation-qualification}" --executable /workspace/.fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu --managed-runtime-manifest /workspace/.fullmag/runtimes/fem-gpu-host/manifest.json'

verify-fem-relaxation-qualification-cuda-release:
    just ensure-managed-fem-runtime
    just verify-fem-relaxation-source-contract
    docker compose --profile fem-gpu run --rm --no-deps \
      -e FULLMAG_RELAXATION_TIMEOUT_S="${FULLMAG_FEM_RELAXATION_CASE_TIMEOUT_S:-900}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; python3 scripts/run_relaxation_qualification_lane.py --lane fem_gpu_public --repo-root /workspace --artifact-root "${FULLMAG_RELAXATION_ARTIFACT_ROOT:-.fullmag/reports/relaxation-qualification}" --executable /workspace/.fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu --managed-runtime-manifest /workspace/.fullmag/runtimes/fem-gpu-host/manifest.json'

verify-fem-relaxation-tpi-contract:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_relaxation_source_contract fem_relaxation_energy_derivative_contract; LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_source_contract; ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_energy_derivative_contract'

verify-relaxation-production-matrix:
    just ensure-python
    receipt_root="${FULLMAG_RELAXATION_RECEIPT_ROOT:-.fullmag/reports/relaxation-qualification}"; artifact_root="${FULLMAG_RELAXATION_ARTIFACT_ROOT:-$receipt_root}"; expected_identity="${FULLMAG_RELAXATION_EXPECTED_IDENTITY:-$receipt_root/expected-identity.json}"; output="${FULLMAG_RELAXATION_MATRIX_OUTPUT:-.fullmag/reports/relaxation-production-matrix/manifest.v1.json}"; mkdir -p "$(dirname "$output")"; PYTHONDONTWRITEBYTECODE=1 "{{repo_python}}" scripts/verify_relaxation_production_matrix.py --receipt-root "$receipt_root" --artifact-root "$artifact_root" --expected-identity "$expected_identity" --source-root "$(pwd)" --output "$output"

# T14 source/API trace contract.  The managed browser smoke remains a separate
# measurement gate; this recipe proves the bounded server model, API mapping,
# publisher propagation and browser observer units without inventing a runtime
# or GPU performance result when browser dependencies are unavailable.
verify-fem-solver-trace-contract:
    PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q scripts/test_validate_fem_solver_trace.py --capture=sys
    CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solver-trace-contract CARGO_INCREMENTAL=0 cargo test -q -p fullmag-runner solver_trace --lib
    CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solver-trace-contract CARGO_INCREMENTAL=0 cargo test -q -p fullmag-cli --bin fullmag trace --
    CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solver-trace-contract CARGO_INCREMENTAL=0 cargo test -q -p fullmag-api --bin fullmag-api trace --
    if [ -d apps/control-room/node_modules ]; then \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      $PNPM_CMD --dir apps/control-room exec vitest run \
        src/kernel/diagnostics/solverTrace.test.ts \
        src/kernel/resources/studyRuntimeResources.test.ts; \
    else \
      echo "browser observer tests not run: apps/control-room/node_modules is unavailable" >&2; \
    fi

verify-fem-demag-amg-policy-contract:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'cd /workspace && FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_demag_amg_policy_has_one_owner_and_effective_abi_provenance -- --exact --nocapture && FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu artifacts::tests::demag_profile_metadata_includes_timing_breakdown -- --exact --nocapture && FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-fem-sys --features build-native tests::regional_field_drive_ffi_layout_matches_native_runtime -- --exact --nocapture'

verify-fem-demag-amg-benchmark-contract:
    python3 -m pytest -q scripts/test_validate_fem_relaxation_runtime_log.py -k 'demag_amg_profile_sweep_parser_and_policy_identity or amg_relax_qualification_ or demag_amg_qualification_suite_rejects_malformed_runtime_signature or demag_amg_qualification_suite_and_recipe_cover_the_exact_matrix'

verify-fem-dependency-stack-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake --fresh -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --parallel 8 --target fem_dependency_stack_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_dependency_stack_contract'

verify-fem-time-domain-native-contract:
    just ensure-python
    PYTHONDONTWRITEBYTECODE=1 "{{repo_python}}" scripts/check_llg_time_domain_contract_docs.py
    PYTHONDONTWRITEBYTECODE=1 "{{repo_python}}" scripts/test_compare_fem_llg_time_domain_qualification.py
    docker compose --profile fem-gpu run --rm -T \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -c 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_interaction_docs_contract fem_mesh_contract fem_frozen_spins_contract fem_oersted_contract fem_state_io_contract fem_snapshot_contract fem_llg_rhs_contract fem_aos_field_contract fem_adaptive_dt_contract fem_rk_explicit_contract fem_rk_transaction_fault_injection_contract fem_stt_contract fem_cuda_tetra_gradient_contract fem_cuda_slonczewski_contract fem_cuda_rk_guard_contract fem_gpu_pageable_scalar_readback_contract fem_gpu_execution_receipt_contract fem_gpu_strict_execution_contract fem_thermal_brown_contract fem_relaxation_source_contract fem_relaxation_energy_derivative_contract fem_relaxation_operator_contract fem_source_facade_gpu_rk_contract fem_gpu_solver_docs_contract fem_cpu_threads_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_interaction_docs_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mesh_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_frozen_spins_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_oersted_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_state_io_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_snapshot_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_rhs_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_aos_field_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_adaptive_dt_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_rk_explicit_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_rk_transaction_fault_injection_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_stt_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_tetra_gradient_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_slonczewski_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_rk_guard_contract && FULLMAG_FEM_FORCE_PAGEABLE_SCALAR_READBACK=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_pageable_scalar_readback_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_execution_receipt_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_strict_execution_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_thermal_brown_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_source_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_energy_derivative_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_relaxation_operator_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_source_facade_gpu_rk_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_solver_docs_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cpu_threads_contract && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-mesh-abi RUSTUP_TOOLCHAIN=nightly cargo test -p fullmag-fem-sys --lib'

verify-fem-mesh-runner-abi-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-mesh-runner-abi cargo test -p fullmag-runner --features fem-gpu runner_mesh_pack_preserves_all_typed_csr_buffers_and_lifetimes'

verify-fem-llg-time-domain-qualification:
    rm -rf .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64
    mkdir -p .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64
    python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/source-snapshot.v1.json
    source_snapshot_sha256="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      -e FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY=raw_tangent_gradient \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/qualification.json'
    python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/source-snapshot.v1.json --output .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/source-snapshot-post.v1.json
    python3 scripts/validate_fem_llg_time_domain_qualification.py .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/qualification.json

verify-fem-antenna-cpu-trajectories:
    mkdir -p .fullmag/reports/fem-antenna-trajectories
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-antenna-trajectories/source-snapshot.v1.json
    source_snapshot_sha256="$("$FULLMAG_STORAGE_PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-antenna-trajectories/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-antenna-trajectories/qualification.json antenna-cpu'
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-antenna-trajectories/source-snapshot.v1.json --output .fullmag/reports/fem-antenna-trajectories/source-snapshot-post.v1.json
    "$FULLMAG_STORAGE_PYTHON" scripts/validate_fem_antenna_trajectories.py .fullmag/reports/fem-antenna-trajectories/qualification.json

verify-fem-antenna-frozen-cpu:
    mkdir -p .fullmag/reports/fem-antenna-frozen
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-antenna-frozen/source-snapshot.v1.json
    source_snapshot_sha256="$("$FULLMAG_STORAGE_PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-antenna-frozen/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-antenna-frozen/qualification.json antenna-frozen-cpu'
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-antenna-frozen/source-snapshot.v1.json --output .fullmag/reports/fem-antenna-frozen/source-snapshot-post.v1.json
    "$FULLMAG_STORAGE_PYTHON" scripts/validate_fem_antenna_frozen.py .fullmag/reports/fem-antenna-frozen/qualification.json

verify-fem-antenna-mixed-cpu:
    mkdir -p .fullmag/reports/fem-antenna-mixed
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-antenna-mixed/source-snapshot.v1.json
    source_snapshot_sha256="$("$FULLMAG_STORAGE_PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-antenna-mixed/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-antenna-mixed/qualification.json antenna-mixed-cpu'
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-antenna-mixed/source-snapshot.v1.json --output .fullmag/reports/fem-antenna-mixed/source-snapshot-post.v1.json
    "$FULLMAG_STORAGE_PYTHON" scripts/validate_fem_antenna_mixed.py .fullmag/reports/fem-antenna-mixed/qualification.json

verify-fem-antenna-mixed-pbc-cpu:
    mkdir -p .fullmag/reports/fem-antenna-mixed-pbc
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-antenna-mixed-pbc/source-snapshot.v1.json
    source_snapshot_sha256="$("$FULLMAG_STORAGE_PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-antenna-mixed-pbc/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-antenna-mixed-pbc/qualification.json antenna-mixed-pbc-cpu'
    "$FULLMAG_STORAGE_PYTHON" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-antenna-mixed-pbc/source-snapshot.v1.json --output .fullmag/reports/fem-antenna-mixed-pbc/source-snapshot-post.v1.json
    "$FULLMAG_STORAGE_PYTHON" scripts/validate_fem_antenna_mixed.py .fullmag/reports/fem-antenna-mixed-pbc/qualification.json

verify-fem-llg-time-domain-qualification-gpu:
    rm -rf .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64
    mkdir -p .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64
    python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/source-snapshot.v1.json
    source_snapshot_sha256="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])' .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/source-snapshot.v1.json)"; docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_FEM_QUALIFICATION_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      -e FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY=raw_tangent_gradient \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_llg_time_domain_qualification && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_llg_time_domain_qualification .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/qualification.json gpu'
    python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/source-snapshot.v1.json --output .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/source-snapshot-post.v1.json
    python3 scripts/validate_fem_llg_time_domain_qualification.py .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/qualification.json --device gpu

verify-fem-llg-time-domain-qualification-production:
    just verify-fem-llg-time-domain-qualification
    just verify-fem-llg-time-domain-qualification-gpu
    python3 scripts/compare_fem_llg_time_domain_qualification.py --cpu .fullmag/reports/fem-llg-time-domain-qualification/cpu-fp64/qualification.json --gpu .fullmag/reports/fem-llg-time-domain-qualification/gpu-fp64/qualification.json --output .fullmag/reports/fem-llg-time-domain-qualification/parity-fp64.json

verify-fem-llg-periodic-antidot-qualification-runtime device="cpu":
    python3 scripts/validate_fem_periodic_antidot_llg_qualification_asset.py examples/assets/fem_periodic_antidot_llg_qualification.problem.json
    just ensure-managed-fem-runtime
    mode="{{device}}"; case "$mode" in cpu|gpu) ;; *) echo "device must be cpu or gpu" >&2; exit 2 ;; esac; \
      root=".fullmag/reports/fem-llg-periodic-antidot-qualification/$mode"; \
      rm -rf "$root"; mkdir -p "$root"; \
      if [ "$mode" = cpu ]; then \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu \
        FULLMAG_FEM_EXECUTION=cpu FULLMAG_RELAX_DEVICE=cpu FULLMAG_FEM_MFEM_DEVICE=cpu \
        FULLMAG_CPU_THREADS=auto \
        '{{gpu_runtime_bin}}' examples/fem_periodic_antidot_llg_qualification.py \
          --backend fem --headless --json --output-dir "$root/artifacts" \
          2>&1 | tee "$root/runtime.log"; \
      else \
        docker compose --profile fem-gpu run --rm \
          -e PYTHONPATH=/workspace/packages/fullmag-py/src \
          -e FULLMAG_PYTHON=/usr/bin/python3 \
          -e FULLMAG_FDM_EXECUTION=cpu \
          -e FULLMAG_FEM_EXECUTION=gpu \
          -e FULLMAG_RELAX_DEVICE=gpu \
          -e FULLMAG_FEM_MFEM_DEVICE=cuda \
          -e FULLMAG_FEM_GPU_DEMAG_MODE=device_hypre_poisson \
          -e FULLMAG_CPU_THREADS=auto \
          -e FULLMAG_HOST_UID="$(id -u)" \
          -e FULLMAG_HOST_GID="$(id -g)" \
          fem-gpu bash -lc 'cd /workspace && \
            trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-llg-periodic-antidot-qualification/gpu 2>/dev/null || true'\'' EXIT && \
            .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
              examples/fem_periodic_antidot_llg_qualification.py \
              --backend fem --headless --json \
              --output-dir .fullmag/reports/fem-llg-periodic-antidot-qualification/gpu/artifacts \
              2>&1 | tee .fullmag/reports/fem-llg-periodic-antidot-qualification/gpu/runtime.log'; \
      fi; \
      python3 scripts/validate_fem_periodic_antidot_llg_qualification_runtime.py \
        "$root" --device "$mode"

verify-fem-llg-periodic-antidot-qualification-production:
    just verify-fem-llg-periodic-antidot-qualification-runtime cpu
    just verify-fem-llg-periodic-antidot-qualification-runtime gpu
    python3 scripts/compare_fem_periodic_antidot_llg_qualification.py \
      --cpu .fullmag/reports/fem-llg-periodic-antidot-qualification/cpu \
      --gpu .fullmag/reports/fem-llg-periodic-antidot-qualification/gpu \
      --output .fullmag/reports/fem-llg-periodic-antidot-qualification/parity-fp64.json

verify-fdm-time-domain-native-contract:
    docker compose --profile fem-gpu run --rm \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu --target fullmag_fdm fdm_llg_time_policy_contract oersted_energy_contract partial_cell_energy_contract demag_observable_contract energy_density_observable_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm/fdm_llg_time_policy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm/oersted_energy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm/partial_cell_energy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm/demag_observable_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native-fdm-cpu/backends/fdm/energy_density_observable_contract && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fdm fdm_llg_time_policy_contract oersted_energy_contract partial_cell_energy_contract demag_observable_contract energy_density_observable_contract async_snapshot_contract smoke_context && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/fdm_llg_time_policy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/oersted_energy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/partial_cell_energy_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/demag_observable_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/energy_density_observable_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/async_snapshot_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fdm/smoke_context'

verify-fdm-gpu-abi-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-plan-abi"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_plan_desc_sentinel_contract; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; cargo test -p fullmag-fdm-sys --test plan_desc_layout -- --nocapture; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_plan_desc_sentinel_contract$"; cargo check -p fullmag-runner --features cuda'

verify-fdm-gpu-dmi-boundary-runtime:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-dmi-boundary"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_dmi_boundary_cuda_runtime region_owned_abi_contract; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_(dmi_boundary_cuda_runtime|region_owned_abi_contract)$"'

verify-fdm-gpu-fsal-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="${FULLMAG_SOURCE_COMMIT:-unknown}" \
      -e FULLMAG_SOURCE_DIFF_SHA256="${FULLMAG_SOURCE_DIFF_SHA256:-unknown}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-fsal"; evidence="$build_dir/fsal-thermal-runtime-v1.json"; mkdir -p "$build_dir"; rm -f "$evidence" "$evidence.tmp"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_fsal_retry_transaction_contract fdm_fsal_thermal_cuda_runtime_contract; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_fsal_(retry_transaction|thermal_cuda_runtime)_contract$"; FULLMAG_FDM_FSAL_CUDA_EVIDENCE_PATH="$evidence.tmp" "$build_dir/native/backends/fdm/fdm_fsal_thermal_cuda_runtime_contract"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"'

verify-fdm-gpu-transaction-contract:
    source_commit="${FULLMAG_SOURCE_COMMIT:-$(git rev-parse HEAD)}"; source_diff_sha256="${FULLMAG_SOURCE_DIFF_SHA256:-$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)}"; \
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-transaction"; evidence="$build_dir/fsal-thermal-runtime-v1.json"; mkdir -p "$build_dir/cargo-home" "$build_dir/cargo-target"; rm -f "$evidence" "$evidence.tmp"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_dmi_boundary_cuda_runtime fdm_fsal_retry_transaction_contract fdm_fsal_thermal_cuda_runtime_contract; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_(dmi_boundary_cuda_runtime|fsal_retry_transaction_contract|fsal_thermal_cuda_runtime_contract)$"; FULLMAG_FDM_FSAL_CUDA_EVIDENCE_PATH="$evidence.tmp" "$build_dir/native/backends/fdm/fdm_fsal_thermal_cuda_runtime_contract"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::tests::llg_checkpoint_wrapper_restores_bitwise_and_rejects_corruption -- --exact --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::tests::public_cuda_step_rolls_back_after_every_integrator_and_final_stats_poll -- --exact --nocapture; python3 -m json.tool "$evidence"'

verify-fdm-gpu-transaction-compute-sanitizer: verify-fdm-gpu-transaction-contract
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      fem-gpu bash -lc 'set -euo pipefail; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-transaction/native"; command -v compute-sanitizer >/dev/null; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; compute-sanitizer --tool memcheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_dmi_boundary_cuda_runtime"; compute-sanitizer --tool memcheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_fsal_thermal_cuda_runtime_contract"; compute-sanitizer --tool synccheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_dmi_boundary_cuda_runtime"'

repair-managed-native-cmake-build-tool build_key:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_CMAKE_BUILD_KEY="{{build_key}}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; key="${FULLMAG_MANAGED_CMAKE_BUILD_KEY:?missing managed CMake build key}"; case "$key" in ""|/*|*..*) echo "invalid managed CMake build key: $key" >&2; exit 2 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:?missing managed native root}/$key"; cache="$build_dir/CMakeCache.txt"; if [ ! -f "$cache" ]; then exit 0; fi; cached_program="$(sed -n "s/^CMAKE_MAKE_PROGRAM:[^=]*=//p" "$cache")"; if [ -z "$cached_program" ] || [ -x "$cached_program" ]; then exit 0; fi; replacement="$(command -v make || command -v gmake || true)"; if [ -z "$replacement" ]; then echo "managed image has no Makefile build program to replace missing $cached_program" >&2; exit 2; fi; echo "repairing stale CMAKE_MAKE_PROGRAM: $cached_program -> $replacement"; cmake -S native -B "$build_dir" -DCMAKE_MAKE_PROGRAM:FILEPATH="$replacement"'

verify-fdm-gpu-endpoint-cache-contract:
    just repair-managed-native-cmake-build-tool fdm-gpu-endpoint-cache/native
    source_commit="${FULLMAG_SOURCE_COMMIT:-$(git rev-parse HEAD)}"; source_diff_sha256="${FULLMAG_SOURCE_DIFF_SHA256:-$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)}"; \
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-endpoint-cache"; evidence="$build_dir/endpoint-cache-qualification-v1.json"; rm -f "$evidence" "$evidence.tmp"; mkdir -p "$build_dir/native" "$build_dir/cargo-home" "$build_dir/cargo-targets"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm endpoint_cache_cuda_runtime fdm_stats_dt_cuda_runtime_contract source_layout_contract; FULLMAG_FDM_ENDPOINT_CACHE_EVIDENCE_PATH="$evidence.tmp" ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^(fdm_endpoint_cache_cuda_runtime|fdm_stats_dt_cuda_runtime_contract|fdm_source_layout_contract)$"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; rustc_identity="$(rustc -Vv | sha256sum | cut -d " " -f 1)"; test -n "$rustc_identity"; export CARGO_TARGET_DIR="$build_dir/cargo-targets/$rustc_identity"; export CARGO_INCREMENTAL=0; cargo test -p fullmag-fdm-sys tests::endpoint_cache_telemetry_v1_has_frozen_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-fdm-sys tests::stats_policy_v1_has_frozen_layout_and_ffi_symbol -- --exact --nocapture; cargo check -p fullmag-runner --features cuda; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::execute::adaptive_batch_tests -- --nocapture'

verify-fdm-gpu-local-pipeline-fusion-contract:
    just repair-managed-native-cmake-build-tool fdm-gpu-local-pipeline-fusion/native
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion"; mkdir -p "$build_dir/native" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm local_pipeline_fusion_cuda_contract local_pipeline_fusion_cuda_benchmark; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_local_pipeline_fusion_cuda_contract$"; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; rustfmt --edition 2021 --check crates/fullmag-fdm-sys/src/lib.rs crates/fullmag-runner/src/fdm/gpu/cuda/native.rs crates/fullmag-runner/src/fdm/gpu/cuda/native/residency.rs crates/fullmag-runner/src/types.rs; cargo test -p fullmag-fdm-sys tests::local_pipeline_telemetry_v1_has_stable_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-runner --features cuda local_pipeline_telemetry_maps_all_runtime_evidence_and_fails_closed -- --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::tests::native_fdm_static_external_profile_reaches_single_grid_effective_field_when_cuda_is_available --lib -- --exact --nocapture; cargo check -p fullmag-runner --features cuda'

verify-fdm-gpu-precision-policy-native-qualification:
    just repair-managed-native-cmake-build-tool fdm-gpu-precision-policy-contract/native
    source_commit="${FULLMAG_SOURCE_COMMIT:-$(git rev-parse HEAD)}"; source_diff_sha256="${FULLMAG_SOURCE_DIFF_SHA256:-$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)}"; \
    docker compose --profile fem-gpu run --rm --no-deps -T \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_root="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-precision-policy-contract"; build_dir="$build_root/native"; evidence="$build_root/precision-policy-qualification-v1.json"; rm -f "$evidence" "$evidence.tmp"; mkdir -p "$build_dir"; bin_dir="${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/bin/fdm-num002"; mkdir -p "$bin_dir"; cmake -S native -B "$build_dir" -DCMAKE_RUNTIME_OUTPUT_DIRECTORY="$bin_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm local_pipeline_fusion_cuda_contract tier_a_compare tier_b_compare fdm_dmi_boundary_cuda_runtime oersted_cuda_runtime prescribed_sot_cuda_runtime adaptive_conditional_graph_contract; FULLMAG_FDM_PRECISION_POLICY_EVIDENCE_PATH="$evidence.tmp" ctest --test-dir "$build_dir/backends/fdm" --verbose --no-tests=error -R "^fdm_(local_pipeline_fusion_cuda_contract|tier_a_compare|tier_b_compare|dmi_boundary_cuda_runtime|oersted_cuda_runtime|prescribed_sot_cuda_runtime|adaptive_conditional_graph_contract)$"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"'

verify-fdm-gpu-precision-policy-contract:
    just repair-managed-native-cmake-build-tool fdm-gpu-precision-policy-contract/native
    docker compose --profile fem-gpu run --rm --no-deps -T \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_root="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-precision-policy-contract"; build_dir="$build_root/native"; mkdir -p "$build_dir" "$build_root/cargo-home" "$build_root/cargo-target"; bin_dir="${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/bin/fdm-num002"; mkdir -p "$bin_dir"; cmake -S native -B "$build_dir" -DCMAKE_RUNTIME_OUTPUT_DIRECTORY="$bin_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm local_pipeline_fusion_cuda_contract; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_local_pipeline_fusion_cuda_contract$"; export FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_root/cargo-home"; export CARGO_TARGET_DIR="$build_root/cargo-target"; export CARGO_INCREMENTAL=0; export CARGO_PROFILE_DEV_DEBUG=0; export CARGO_PROFILE_TEST_DEBUG=0; rustfmt --edition 2021 --check crates/fullmag-cli/src/orchestrator.rs crates/fullmag-fdm-sys/src/lib.rs crates/fullmag-ir/src/execution.rs crates/fullmag-ir/src/lib.rs crates/fullmag-ir/src/mesh_hints.rs crates/fullmag-ir/src/plan.rs crates/fullmag-ir/src/study.rs crates/fullmag-plan/src/fdm.rs crates/fullmag-plan/src/tests.rs crates/fullmag-runner/src/fdm/gpu/cuda/native.rs crates/fullmag-runner/src/fdm/gpu/cuda/native/residency.rs crates/fullmag-runner/src/types.rs; cargo test -p fullmag-fdm-sys tests::precision_policy_telemetry_v1_has_stable_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-ir fdm_precision_policy --lib -- --nocapture; cargo test -p fullmag-ir fdm_single_precision_plan_serializes_complete_numeric_policy --lib -- --nocapture; cargo test -p fullmag-plan fdm_cuda_fp32_resolves_complete_numeric_policy --lib -- --nocapture; cargo test -p fullmag-plan tests::fdm_cuda_rejects_authored_precision_policy_that_conflicts_with_precision --lib -- --exact --nocapture; cargo test -p fullmag-runner --features cuda native_precision_policy --lib -- --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::tests::native_fdm_thin_film_demag_matches_cpu_reference_when_cuda_is_available --lib -- --exact --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::tests::native_fdm_periodic_truncated_demag_matches_cpu_reference_when_cuda_is_available --lib -- --exact --nocapture; cargo test -p fullmag-runner --features cuda execution_provenance_serializes_explicit_fdm_gpu_receipt --lib -- --nocapture; cargo check -p fullmag-runner --features cuda; cargo check -p fullmag-cli'
    PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" "{{repo_python}}" -m pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_api.py -k fdm_precision_policy

verify-fdm-gpu-local-pipeline-compute-sanitizer: verify-fdm-gpu-local-pipeline-fusion-contract
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      fem-gpu bash -lc 'set -euo pipefail; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion/native"; command -v compute-sanitizer >/dev/null; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; compute-sanitizer --tool memcheck --error-exitcode 99 "$build_dir/backends/fdm/local_pipeline_fusion_cuda_contract"; compute-sanitizer --tool synccheck --error-exitcode 99 "$build_dir/backends/fdm/local_pipeline_fusion_cuda_contract"'

preflight-fdm-gpu-local-pipeline-profiler:
    docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'set -euo pipefail; pinned=/opt/nvidia/nsight-compute/2024.1.1/host/target-linux-x64; if [ -d "$pinned" ]; then export PATH="$pinned:$PATH"; fi; for tool in nsys ncu; do if ! command -v "$tool" >/dev/null; then echo "status=unavailable: $tool is missing from managed fem-gpu image" >&2; exit 2; fi; "$tool" --version; done'

benchmark-fdm-gpu-local-pipeline-smoke: verify-fdm-gpu-local-pipeline-fusion-contract
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      fem-gpu bash -lc 'set -euo pipefail; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion/native/backends/fdm"; export LD_LIBRARY_PATH="$build_dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; for precision in fp64 fp32; do for cells in 1024 65536 1048576; do case "$cells" in 1024) steps=500 ;; 65536) steps=200 ;; 1048576) steps=40 ;; esac; for mode in fused unfused; do "$build_dir/local_pipeline_fusion_cuda_benchmark" "$cells" "$steps" "$mode" "$precision"; done; done; done'

verify-fdm-gpu-local-pipeline-performance: verify-fdm-gpu-local-pipeline-fusion-contract preflight-fdm-gpu-local-pipeline-profiler
    source_commit="$(git rev-parse HEAD)"; source_diff_sha256="$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)"; \
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_root="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion"; build_dir="$build_root/native/backends/fdm"; evidence_dir="$build_root/evidence"; raw="$evidence_dir/performance-v1.raw.jsonl"; candidate="$raw.tmp"; summary="$evidence_dir/performance-v1.json"; mkdir -p "$evidence_dir"; rm -f "$candidate"; export LD_LIBRARY_PATH="$build_dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; python3 -m unittest scripts.test_fdm_gpu_local_pipeline_benchmark_gate; for repetition in 1 2 3 4 5; do if [ $((repetition % 2)) -eq 0 ]; then modes="unfused fused"; else modes="fused unfused"; fi; for precision in fp64 fp32; do for cells in 1024 65536 1048576; do case "$cells" in 1024) steps=500 ;; 65536) steps=200 ;; 1048576) steps=40 ;; esac; for mode in $modes; do "$build_dir/local_pipeline_fusion_cuda_benchmark" "$cells" "$steps" "$mode" "$precision" >> "$candidate"; done; done; done; done; python3 scripts/fdm_gpu_local_pipeline_benchmark_gate.py --input "$candidate" --output "$summary" --repetitions 5 --source-commit "$FULLMAG_SOURCE_COMMIT" --source-diff-sha256 "$FULLMAG_SOURCE_DIFF_SHA256"; mv "$candidate" "$raw"; python3 -m json.tool "$summary"'

preflight-fdm-gpu-local-pipeline-profiler-access: verify-fdm-gpu-local-pipeline-fusion-contract preflight-fdm-gpu-local-pipeline-profiler
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      fem-gpu bash -lc 'set -euo pipefail; pinned=/opt/nvidia/nsight-compute/2024.1.1/host/target-linux-x64; export PATH="$pinned:$PATH"; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion/native/backends/fdm"; export LD_LIBRARY_PATH="$build_dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; ncu --target-processes all --kernel-name "regex:combine_effective_field_fp64_kernel" --launch-count 1 --metrics gpu__time_duration.sum --csv "$build_dir/local_pipeline_fusion_cuda_benchmark" 1024 1 fused fp64'

capture-fdm-gpu-local-pipeline-nsys-smoke: verify-fdm-gpu-local-pipeline-fusion-contract preflight-fdm-gpu-local-pipeline-profiler
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      fem-gpu bash -lc 'set -euo pipefail; pinned=/opt/nvidia/nsight-compute/2024.1.1/host/target-linux-x64; export PATH="$pinned:$PATH"; build_root="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-local-pipeline-fusion"; build_dir="$build_root/native/backends/fdm"; evidence="$build_root/evidence/nsys-smoke"; mkdir -p "$evidence"; export LD_LIBRARY_PATH="$build_dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; FULLMAG_FDM_BENCHMARK_PROFILE_RANGE=1 nsys profile --force-overwrite=true --trace=cuda --sample=none --cpuctxsw=none --capture-range=cudaProfilerApi --capture-range-end=stop --output "$evidence/fp64-medium-fused" "$build_dir/local_pipeline_fusion_cuda_benchmark" 65536 10 fused fp64; nsys stats --force-overwrite=true --force-export=true --report cuda_api_sum,cuda_gpu_kern_sum --format csv --output "$evidence/fp64-medium-fused-stats" "$evidence/fp64-medium-fused.nsys-rep"; api_csv="$evidence/fp64-medium-fused-stats_cuda_api_sum.csv"; kernel_csv="$evidence/fp64-medium-fused-stats_cuda_gpu_kern_sum.csv"; if [ ! -s "$kernel_csv" ] || [ "$(wc -l < "$kernel_csv")" -le 1 ]; then echo "status=unavailable: Nsight Systems report contains no CUDA kernel activity" >&2; exit 3; fi; if grep -Eq "cuda(Malloc|Free|MallocAsync|FreeAsync)" "$api_csv"; then echo "hot-loop CUDA allocation detected" >&2; exit 1; fi; find "$evidence" -maxdepth 1 -type f -printf "%f\n" | sort'

verify-fdm-gpu-workspace-contract:
    just repair-managed-native-cmake-build-tool fdm-gpu-workspace-contract/native
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_root="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-workspace-contract"; build_dir="$build_root/native"; mkdir -p "$build_dir" "$build_root/cargo-home" "$build_root/cargo-target"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm multilayer_abi_v2_contract multilayer_create_v2_contract batched_demag_fft_contract oersted_cuda_runtime; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_(multilayer_abi_v2_contract|multilayer_create_v2_contract|batched_demag_fft_contract|oersted_cuda_runtime)$"; export FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_root/cargo-home"; export CARGO_TARGET_DIR="$build_root/cargo-target"; export CARGO_INCREMENTAL=0; rustfmt --edition 2021 --check crates/fullmag-fdm-sys/src/lib.rs crates/fullmag-runner/src/fdm/gpu/cuda/native.rs crates/fullmag-runner/src/fdm/gpu/cuda/native/residency.rs crates/fullmag-runner/src/types.rs; cargo test -p fullmag-fdm-sys tests::gpu_workspace_telemetry_v1_has_stable_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-fdm-sys tests::llg_checkpoint_info_v4_binds_the_workspace_dependency_layout -- --exact --nocapture; cargo test -p fullmag-runner --features cuda gpu_workspace_telemetry_maps_setup_evidence_and_rejects_hot_loop_allocation -- --nocapture; cargo test -p fullmag-runner execution_provenance_serializes_explicit_fdm_gpu_receipt -- --nocapture; cargo check -p fullmag-runner --features cuda'

verify-fem-gpu-rk-transaction-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fem-gpu-rk-transaction"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fem_rk_explicit_contract fem_rk_transaction_fault_injection_contract fem_cuda_rk_guard_contract fem_source_facade_gpu_rk_contract fem_relaxation_source_contract fem_mixed_p1_contract; ctest --test-dir "$build_dir/native/backends/fem" --output-on-failure --no-tests=error -R "^fem_(rk_explicit|rk_transaction_fault_injection|cuda_rk_guard|source_facade_gpu_rk|relaxation_source)_contract$"; export FULLMAG_FEM_LIB_DIR="$build_dir/native/backends/fem"; export LD_LIBRARY_PATH="$FULLMAG_FEM_LIB_DIR:${LD_LIBRARY_PATH:-}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; rustfmt --edition 2021 --check crates/fullmag-fem-sys/src/lib.rs crates/fullmag-runner/src/native_fem.rs crates/fullmag-runner/src/solver_profile.rs crates/fullmag-runner/src/types.rs; cargo test -p fullmag-fem-sys --lib; cargo check -p fullmag-runner; FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cuda FULLMAG_MIXED_P1_NCG_TRANSACTION_ONLY=1 "$build_dir/native/backends/fem/fem_mixed_p1_contract"'

verify-fem-cpu-representation-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fem-cpu-representation"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fem_aos_field_contract fem_mfem_context_contract fem_frozen_spins_contract fem_state_contract fem_state_io_contract fem_mesh_contract fem_material_fields_contract fem_element_quadrature_material_contract fem_dmi_contract fem_effective_field_contract fem_llg_rhs_contract fem_rk_explicit_contract fem_relaxation_source_contract fem_relaxation_energy_derivative_contract; ctest --test-dir "$build_dir/native/backends/fem" --output-on-failure --no-tests=error -R "^fem_(aos_field|mfem_context|frozen_spins|state|state_io|mesh|material_fields|element_quadrature_material|dmi|effective_field|llg_rhs|rk_explicit|relaxation_source|relaxation_energy_derivative)_contract$"; export FULLMAG_FEM_LIB_DIR="$build_dir/native/backends/fem"; export LD_LIBRARY_PATH="$FULLMAG_FEM_LIB_DIR:${LD_LIBRARY_PATH:-}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; rustfmt --edition 2021 --check crates/fullmag-fem-sys/src/lib.rs crates/fullmag-quantities/src/lib.rs crates/fullmag-quantities/src/step_data.rs crates/fullmag-runner/src/native_fem.rs crates/fullmag-runner/src/types.rs; cargo test -p fullmag-fem-sys --lib representation_receipt_v1_layout_is_versioned_and_stable -- --nocapture; cargo test -p fullmag-runner --features fem-gpu representation_receipt_ -- --nocapture; cargo test -p fullmag-runner --features fem-gpu demag_profile_step_stats_flow_into_diagnostics -- --nocapture; cargo check -p fullmag-runner --features fem-gpu'

verify-fdm-gpu-strict-residency:
    source_commit="$(git rev-parse HEAD)"; source_diff_sha256="$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)"; \
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-strict-residency"; evidence_dir="$build_dir/evidence"; final="$evidence_dir/execution-receipt.v2.json"; candidate="$evidence_dir/execution-receipt.v2.candidate.json"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target" "$evidence_dir"; python3 scripts/fdm_gpu_strict_residency_evidence.py init --final "$final" --candidate "$candidate"; python3 scripts/test_fdm_gpu_strict_residency_evidence.py; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_device_residency_receipt_contract; FULLMAG_FDM_GPU_RESIDENCY_EVIDENCE_PATH="$candidate" "$build_dir/native/backends/fdm/fdm_device_residency_receipt_contract"; test -s "$candidate"; python3 -m json.tool "$candidate" >/dev/null; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_device_residency_receipt_contract$"; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::native::residency::tests -- --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::route::tests -- --nocapture; python3 scripts/fdm_gpu_strict_residency_evidence.py publish --final "$final" --candidate "$candidate"; python3 -m json.tool "$final"'

verify-fdm-gpu-adaptive-control-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-/mnt/fullmag-zfn2-native}:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; mount_type="$(findmnt -n -o FSTYPE -T /mnt/fullmag-zfn2-native)"; mount_source="$(findmnt -n -o SOURCE -T /mnt/fullmag-zfn2-native)"; test "$mount_type" = ext4; case "$mount_source" in /dev/loop*) ;; *) echo "managed native root must be the loop-backed ext4 mount, got $mount_source ($mount_type)" >&2; exit 1 ;; esac; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-adaptive-control"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm fdm_llg_time_policy_contract adaptive_error_reduction_contract adaptive_conditional_graph_contract; ctest --test-dir "$build_dir/native/backends/fdm" --output-on-failure --no-tests=error -R "^fdm_(llg_time_policy|adaptive_error_reduction|adaptive_conditional_graph)_contract$"; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$build_dir/cargo-home"; export CARGO_TARGET_DIR="$build_dir/cargo-target"; export CARGO_INCREMENTAL=0; cargo test -p fullmag-fdm-sys tests::adaptive_attempt_v1_is_a_fixed_batched_trace_record -- --exact --nocapture; cargo test -p fullmag-fdm-sys tests::adaptive_execution_telemetry_v1_has_stable_layout -- --exact --nocapture; cargo test -p fullmag-fdm-sys tests::adaptive_numerics_telemetry_v1_has_stable_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-fdm-sys tests::adaptive_batch_step_v1_has_stable_layout_and_ffi_symbol -- --exact --nocapture; cargo test -p fullmag-plan adaptive_cuda_fdm_spin_transport_fails_in_planner_before_runtime -- --nocapture; cargo test -p fullmag-plan adaptive_fdm_geometry_guards_are_cuda_only_and_preserved -- --nocapture; cargo test -p fullmag-runner --features cuda incompatible_adaptive_cuda_policies_fail_before_ffi -- --nocapture; cargo test -p fullmag-runner --features cuda adaptive_batch_tests -- --nocapture; cargo test -p fullmag-runner --features cuda copy_adaptive_attempt_summary -- --nocapture; cargo test -p fullmag-runner --features cuda adaptive_execution_telemetry_maps_realization_and_all_counters -- --nocapture; cargo test -p fullmag-runner --features cuda adaptive_numerics_telemetry_maps_semantics_and_counters -- --nocapture; cargo test -p fullmag-runner execution_provenance_serializes_explicit_fdm_gpu_receipt -- --nocapture'

verify-fdm-observable-materialization-parity:
    just repair-managed-native-cmake-build-tool fdm-observable-materialization-parity/native
    source_commit="${FULLMAG_SOURCE_COMMIT:-$(git rev-parse HEAD)}"; source_diff_sha256="${FULLMAG_SOURCE_DIFF_SHA256:-$(git diff HEAD --binary | sha256sum | cut -d ' ' -f 1)}"; \
    docker compose --profile fem-gpu run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      -e FULLMAG_SOURCE_COMMIT="$source_commit" \
      -e FULLMAG_SOURCE_DIFF_SHA256="$source_diff_sha256" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir=/mnt/fullmag-zfn2-native/fdm-observable-materialization-parity; cargo_home="$build_dir/cargo-home"; rustc_identity="$(rustc -Vv | sha256sum | cut -d " " -f 1)"; test -n "$rustc_identity"; cargo_target="$build_dir/cargo-targets/$rustc_identity"; evidence_dir="$build_dir/evidence"; mkdir -p "$build_dir" "$cargo_home" "$cargo_target" "$evidence_dir"; cmake -S native -B "$build_dir/native" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir/native" --target fullmag_fdm energy_density_observable_contract demag_observable_contract async_snapshot_contract smoke_context; export FULLMAG_FDM_LIB_DIR="$build_dir/native/backends/fdm"; export LD_LIBRARY_PATH="$FULLMAG_FDM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$cargo_home"; export CARGO_TARGET_DIR="$cargo_target"; export CARGO_INCREMENTAL=0; log="$evidence_dir/cargo-tests.log"; : > "$log"; for test_name in native_fdm_fp64_observable_fields_and_densities_match_cpu_reference_when_cuda_is_available native_fdm_single_precision_stays_close_to_double_when_cuda_is_available native_fdm_single_precision_f32_transfers_match_f64_exports_when_cuda_is_available native_fdm_single_precision_energy_density_snapshots_match_double_and_global_energy_when_cuda_is_available; do cargo test -p fullmag-runner --features cuda "$test_name" -- --nocapture 2>&1 | tee -a "$log"; done; FULLMAG_FDM_OBSERVABLE_EVIDENCE_PATH="$evidence_dir/qualification.json.tmp" FULLMAG_FDM_OBSERVABLE_TEST_LOG="$log" python3 -c "import json, os, pathlib; p=pathlib.Path(os.environ[\"FULLMAG_FDM_OBSERVABLE_EVIDENCE_PATH\"]); p.write_text(json.dumps({\"schema_version\":\"fdm_observable_materialization_parity.v1\",\"qualification_status\":\"passed\",\"source_commit\":os.environ[\"FULLMAG_SOURCE_COMMIT\"],\"source_diff_sha256\":os.environ[\"FULLMAG_SOURCE_DIFF_SHA256\"],\"test_log\":os.environ[\"FULLMAG_FDM_OBSERVABLE_TEST_LOG\"],\"tests\":[\"native_fdm_fp64_observable_fields_and_densities_match_cpu_reference_when_cuda_is_available\",\"native_fdm_single_precision_stays_close_to_double_when_cuda_is_available\",\"native_fdm_single_precision_f32_transfers_match_f64_exports_when_cuda_is_available\",\"native_fdm_single_precision_energy_density_snapshots_match_double_and_global_energy_when_cuda_is_available\"]}, indent=2)+\"\\n\")"; mv "$evidence_dir/qualification.json.tmp" "$evidence_dir/qualification.json"; python3 -m json.tool "$evidence_dir/qualification.json"'

verify-fdm-cpu-m1-charge-native-contract:
    docker compose run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-cpu bash -lc 'cd /workspace && build_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-charge && cargo_home="$build_dir/cargo-home" && cargo_target="$build_dir/cargo-target" && rust_output="$build_dir/rust-charge-parity-v1.txt" && small_rust_output="$build_dir/rust-charge-parity-small-current-v1.txt" && mkdir -p "$cargo_home" "$cargo_target" && cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fdm_cpu_charge_transport_contract && ctest --test-dir "$build_dir/backends/fdm" --verbose -R "^fdm_cpu_charge_" && CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo run -p fullmag-engine --example fdm_charge_oracle_v1 -- backends/fdm/tests/fixtures/charge_parity_v1.txt "$rust_output" && "$build_dir/backends/fdm/fdm_cpu_charge_transport_contract" --compare-rust backends/fdm/tests/fixtures/charge_parity_v1.txt "$rust_output" && CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo run -p fullmag-engine --example fdm_charge_oracle_v1 -- backends/fdm/tests/fixtures/charge_parity_small_current_v1.txt "$small_rust_output" && "$build_dir/backends/fdm/fdm_cpu_charge_transport_contract" --compare-rust backends/fdm/tests/fixtures/charge_parity_small_current_v1.txt "$small_rust_output"'

verify-fdm-cpu-m1-spin-native-contract:
    docker compose run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-cpu bash -lc 'cd /workspace && build_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-spin && cargo_home="$build_dir/cargo-home" && cargo_target="$build_dir/cargo-target" && rust_output="$build_dir/rust-spin-parity-v1.txt" && mkdir -p "$cargo_home" "$cargo_target" && cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fdm_cpu_charge_transport_contract fdm_cpu_spin_transport_contract fdm_cpu_spin_transport_parity && ctest --test-dir "$build_dir/backends/fdm" --verbose -R "^fdm_cpu_(charge|spin)_transport_contract$" && CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo run -p fullmag-engine --example fdm_spin_oracle_v1 -- backends/fdm/tests/fixtures/spin_parity_v1.txt "$rust_output" && "$build_dir/backends/fdm/fdm_cpu_spin_transport_parity" backends/fdm/tests/fixtures/spin_parity_v1.txt "$rust_output"'

verify-fdm-cpu-m1-transport-abi-contract:
    docker compose run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-cpu bash -lc 'cd /workspace && build_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-binding && cargo_home="$build_dir/cargo-home" && cargo_target="$build_dir/cargo-target" && mkdir -p "$cargo_home" "$cargo_target" && cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fullmag_fdm fdm_cpu_transport_abi_v1_contract fdm_gpu_transport_cpu_only_symbol_graph fdm_gpu_transport_layout_abi_v1_c11_contract && ctest --test-dir "$build_dir/backends/fdm" --verbose -R "^(fdm_cpu_transport_abi_v1_contract|fdm_gpu_transport_cpu_only_symbol_graph|fdm_gpu_transport_layout_abi_v1_c11_contract)$" && nm -D "$build_dir/backends/fdm/libfullmag_fdm.so" | grep -E "fullmag_fdm_(cpu_(transport_is_available|charge_solve|steady_spin_solve|charge_result_destroy)|gpu_transport_(context_create|context_destroy|static_descriptor_upload))_v1" && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys tests::cpu_transport_abi_layout_manifest_matches_every_rust_record_field -- --exact --nocapture && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys --doc fullmag_fdm_cpu_charge_result_v1 -- --nocapture && CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-plan native_m1_v1 -- --nocapture && CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-plan specified_current_density_resolves_exact_external_faces_with_area_and_sign -- --nocapture && FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --features fdm-native-cpu native_m1_v1 -- --nocapture'

verify-fdm-gpu-m1-layout-abi-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-layout"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; evidence="$build_dir/fdm-gpu-m1-layout-abi-v1.json"; rm -f "$evidence" "$evidence.tmp"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_transport_layout_abi_v1_contract fdm_gpu_transport_registry_fail_closed_v1_contract fdm_gpu_transport_checkpoint_semantic_v1_contract fdm_gpu_transport_layout_abi_v1_c11_contract; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$build_dir/cargo-home" CARGO_TARGET_DIR="$build_dir/cargo-target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys gpu_transport_abi_v1::tests -- --nocapture; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure -R "^fdm_gpu_transport_(layout_abi_v1(_c11)?|registry_fail_closed_v1|checkpoint_semantic_v1)_contract$"; FULLMAG_FDM_GPU_M1_EVIDENCE_PATH="$evidence" "$build_dir/backends/fdm/fdm_gpu_transport_layout_abi_v1_contract"; test -s "$evidence"; python3 -m json.tool "$evidence"'

verify-frozen-spins-fdm-cuda:
    docker compose --profile fem-gpu run --rm --no-deps -T \
      -v "${FULLMAG_MANAGED_NATIVE_DOCKER_SOURCE:-fullmag-frozen-spins-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -c 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-frozen-spins-contract"; exec 9>"${build_dir}.qualification.lock"; flock -n 9 || { echo "Frozen Spins CUDA qualification build is already active" >&2; exit 75; }; run_id="$(python3 -c "import uuid; print(uuid.uuid4())")"; run_dir="/workspace/artifacts/qualification/frozen-spins/fdm-cuda/runs/$run_id"; mkdir -p "$build_dir/cargo-home" "$build_dir/cargo-target" "$run_dir"; source_identity="$run_dir/source-snapshot.v2.json"; source_identity_post="$run_dir/source-snapshot-post.v2.json"; native_raw="$run_dir/native-runtime.raw.v1.json"; parity_raw="$run_dir/cpu-gpu-parity.raw.v1.json"; evidence="$run_dir/fdm-frozen-spins-cuda-runtime-evidence-v1.json"; python3 scripts/capture_source_snapshot_identity.py --repo-root /workspace --ignore-non-runtime-dirty --output "$source_identity"; source_snapshot_sha256="$(python3 -c "import json,sys; print(json.load(open(sys.argv[1], encoding=\"utf-8\"))[\"source_snapshot_sha256\"])" "$source_identity")"; cmake -S native -B "$build_dir" -DCMAKE_MAKE_PROGRAM="${FULLMAG_CMAKE_MAKE_PROGRAM:-/usr/bin/make}" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm frozen_spins_abi_contract fdm_frozen_spins_cuda_runtime_contract; native_library="$build_dir/backends/fdm/libfullmag_fdm.so"; test -s "$native_library"; native_build_sha256="$(sha256sum "$native_library" | cut -d " " -f 1)"; export FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$build_dir/cargo-home" CARGO_TARGET_DIR="$build_dir/cargo-target" CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=nightly FULLMAG_FDM_GPU_INDEX=0 FULLMAG_FROZEN_SPINS_RUN_ID="$run_id" FULLMAG_FROZEN_SPINS_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" FULLMAG_FROZEN_SPINS_NATIVE_BUILD_SHA256="$native_build_sha256"; require_tests() { expected="$1"; log="$2"; shift 2; "$@" 2>&1 | tee "$log"; grep -Eq "test result: ok\\. ${expected} passed; 0 failed" "$log"; }; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure --no-tests=error -R "^(fdm_frozen_spins_abi_contract|fdm_frozen_spins_cuda_runtime_contract)$"; require_tests 1 "$run_dir/rust-ffi-plan-extension.log" cargo test -p fullmag-fdm-sys --lib "tests::frozen_spins_v1_is_an_append_only_nullable_plan_extension" -- --exact --nocapture; require_tests 1 "$run_dir/runner-capability.log" cargo test -p fullmag-runner --features cuda --lib "fdm::gpu::cuda::native::tests::native_fdm_frozen_spins_capability_gate_accepts_advertised_single_grid_lane" -- --exact --nocapture; require_tests 3 "$run_dir/native-boundary-rejection.log" cargo test -p fullmag-runner --features cuda --lib "fdm::gpu::cuda::native::frozen_spins_native_boundary_tests::" -- --nocapture; export FULLMAG_FDM_FROZEN_SPINS_CPU_GPU_PARITY_PATH="$parity_raw"; require_tests 1 "$run_dir/cpu-gpu-parity.log" cargo test -p fullmag-runner --features cuda --lib "fdm::gpu::cuda::native::tests::native_fdm_frozen_spins_cpu_gpu_parity_when_cuda_is_available" -- --exact --nocapture; test -s "$parity_raw"; python3 -m json.tool "$parity_raw" >/dev/null; export FULLMAG_FDM_FROZEN_SPINS_CUDA_EVIDENCE_PATH="$native_raw"; "$build_dir/backends/fdm/fdm_frozen_spins_cuda_runtime_contract" 2>&1 | tee "$run_dir/native-runtime.log"; test -s "$native_raw"; python3 -m json.tool "$native_raw" >/dev/null; require_tests 1 "$run_dir/interactive-hot-rebuild.log" cargo test -p fullmag-runner --features cuda --lib "interactive_runtime::tests::interactive_cuda_rebuild_reactivation_preserves_continuation_epoch_and_quantity" -- --exact --nocapture; require_tests 5 "$run_dir/checkpoint-suite.log" cargo test -p fullmag-runner --lib "constraints::checkpoint::tests::" -- --nocapture; require_tests 1 "$run_dir/checkpoint-reference-restore.log" cargo test -p fullmag-runner --features cuda --lib "fdm::cpu::reference::tests::frozen_spins_checkpoint_round_trip_restores_reference_without_selector_recapture" -- --exact --nocapture; python3 -c "import unittest; from scripts import test_finalize_frozen_spins_fdm_cuda_evidence as module; count=unittest.defaultTestLoader.loadTestsFromModule(module).countTestCases(); assert count > 0, count"; python3 -m unittest scripts.test_finalize_frozen_spins_fdm_cuda_evidence -v; python3 scripts/capture_source_snapshot_identity.py --repo-root /workspace --ignore-non-runtime-dirty --compare "$source_identity" --output "$source_identity_post"; python3 scripts/finalize_frozen_spins_fdm_cuda_evidence.py --input "$native_raw" --parity "$parity_raw" --source-identity "$source_identity" --native-library "$native_library" --run-id "$run_id" --gpu-ordinal 0 --output "$evidence"; test -s "$evidence"; python3 -m json.tool "$evidence"; printf "FROZEN_SPINS_FDM_CUDA_RUN_DIR=%s\n" "$run_dir"'

verify-frozen-spins-fdm-cpu:
    docker compose run --rm --no-deps -T \
      fem-cpu bash -c 'set -euo pipefail; cd /workspace; build_root="${FULLMAG_FROZEN_SPINS_FDM_CPU_BUILD_ROOT:-/workspace/target/frozen-spins-fdm-cpu-managed}"; evidence_dir="/workspace/artifacts/qualification/frozen-spins/fdm-cpu"; log="$evidence_dir/fdm-frozen-spins-cpu-scientific-v1.log"; evidence="$evidence_dir/fdm-frozen-spins-cpu-scientific-v1.json"; mkdir -p "$build_root/cargo-home" "$build_root/cargo-target" "$evidence_dir"; rm -f "$log" "$log.tmp" "$evidence" "$evidence.tmp"; export CARGO_HOME="$build_root/cargo-home" CARGO_TARGET_DIR="$build_root/cargo-target" CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=nightly; python3 -m unittest scripts.test_build_frozen_spins_fdm_cpu_scientific_evidence -v; cargo test -p fullmag-runner --test physics_validation "fdm_relaxation::frozen_spins_" -- --nocapture 2>&1 | tee "$log.tmp"; cargo test -p fullmag-runner --lib "fdm::cpu::reference::tests::frozen_spins_checkpoint_round_trip_restores_reference_without_selector_recapture" -- --exact --nocapture 2>&1 | tee -a "$log.tmp"; cargo test -p fullmag-runner --lib "fdm::cpu::reference::tests::abm3_frozen_spins_checkpoint_resume_is_bitwise_identical" -- --exact --nocapture 2>&1 | tee -a "$log.tmp"; mv "$log.tmp" "$log"; python3 scripts/build_frozen_spins_fdm_cpu_scientific_evidence.py --log "$log" --output "$evidence.tmp"; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"'

verify-frozen-spins-fdm-multilayer:
    docker compose run --rm --no-deps -T \
      fem-cpu bash -c 'set -euo pipefail; cd /workspace; build_root="${FULLMAG_FROZEN_SPINS_FDM_MULTILAYER_BUILD_ROOT:-/workspace/target/frozen-spins-fdm-multilayer-managed}"; evidence_dir="/workspace/artifacts/qualification/frozen-spins/fdm-multilayer"; log="$evidence_dir/fdm-frozen-spins-multilayer-v1.log"; evidence="$evidence_dir/fdm-frozen-spins-multilayer-v1.json"; mkdir -p "$build_root/cargo-home" "$build_root/cargo-target" "$evidence_dir"; rm -f "$log" "$log.tmp" "$evidence" "$evidence.tmp"; export CARGO_HOME="$build_root/cargo-home" CARGO_TARGET_DIR="$build_root/cargo-target" CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=nightly; cargo test -p fullmag-runner --lib "fdm::cpu::multilayer_reference::tests::multilayer_" -- --nocapture 2>&1 | tee "$log.tmp"; cargo test -p fullmag-plan --lib "tests::staged_cpu_multilayer_selects_stateful_abm3" -- --exact --nocapture 2>&1 | tee -a "$log.tmp"; mv "$log.tmp" "$log"; python3 scripts/build_frozen_spins_fdm_multilayer_evidence.py --log "$log" --output "$evidence.tmp"; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"'

verify-frozen-spins-cross-discretization-runtime:
    cargo run -p fullmag-runner --example frozen_spins_cross_discretization_runtime -- --output artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-v1.json
    if command -v python3 >/dev/null 2>&1; then python3 scripts/build_frozen_spins_cross_discretization_runtime_evidence.py --input artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-v1.json --output artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-evidence-v1.json; else python scripts/build_frozen_spins_cross_discretization_runtime_evidence.py --input artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-v1.json --output artifacts/qualification/frozen-spins/cross-discretization/frozen-spins-cross-discretization-runtime-evidence-v1.json; fi
    if command -v python3 >/dev/null 2>&1; then python3 -m unittest scripts.test_build_frozen_spins_cross_discretization_runtime_evidence scripts.test_build_frozen_spins_cross_discretization_evidence; else python -m unittest scripts.test_build_frozen_spins_cross_discretization_runtime_evidence scripts.test_build_frozen_spins_cross_discretization_evidence; fi

verify-frozen-spins-fem-gpu:
    docker compose --profile fem-gpu run --rm --no-deps -T \
      -v "${FULLMAG_MANAGED_NATIVE_DOCKER_SOURCE:-${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -c 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fem-frozen-spins-gpu-contract"; evidence_dir="/workspace/artifacts/qualification/frozen-spins/fem-gpu"; evidence="$evidence_dir/fem-frozen-spins-gpu-runtime-evidence-v1.json"; log="$evidence_dir/fem-frozen-spins-gpu-contract.log"; source_identity="$evidence_dir/source-identity.json"; mkdir -p "$build_dir" "$evidence_dir" /workspace/target/frozen-spins-fem-gpu; rm -f "$evidence" "$evidence.tmp" "$log" "$log.tmp" "$source_identity" "$source_identity.tmp"; python3 scripts/capture_source_snapshot_identity.py --repo-root /workspace --ignore-non-runtime-dirty --output "$source_identity.tmp"; mv "$source_identity.tmp" "$source_identity"; python3 scripts/test_build_frozen_spins_fem_gpu_evidence.py; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fem_frozen_spins_contract; export FULLMAG_FEM_LIB_DIR="$build_dir/backends/fem" LD_LIBRARY_PATH="$build_dir/backends/fem:/opt/fullmag-deps/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_TARGET_DIR=/workspace/target/frozen-spins-fem-gpu CARGO_INCREMENTAL=0 RUSTUP_TOOLCHAIN=nightly; "$build_dir/backends/fem/fem_frozen_spins_contract" 2>&1 | tee "$log.tmp"; mv "$log.tmp" "$log"; python3 scripts/build_frozen_spins_fem_gpu_evidence.py --test-log "$log" --source-identity "$source_identity" --output "$evidence.tmp"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; cargo test -p fullmag-runner --features fem-gpu capabilities::tests::frozen_spins_execution_capability_is_lane_and_precision_specific -- --exact --nocapture; cargo test -p fullmag-runner --features fem-gpu interactive_fem_gpu_rebuild_reactivation_preserves_continuation_epoch_and_quantity -- --nocapture; python3 -m unittest scripts.test_finalize_frozen_spins_fem_gpu_evidence -v; python3 scripts/finalize_frozen_spins_fem_gpu_evidence.py --input "$evidence.tmp" --output "$evidence"; rm -f "$evidence.tmp"; python3 -m json.tool "$evidence"'

verify-frozen-spins-v1-scope:
    if command -v python3 >/dev/null 2>&1; then python3 scripts/validate_frozen_spins_v1_scope.py && python3 -m unittest scripts.test_validate_frozen_spins_v1_scope -v; else python scripts/validate_frozen_spins_v1_scope.py && python -m unittest scripts.test_validate_frozen_spins_v1_scope -v; fi

capture-frozen-spins-source-identity output="artifacts/qualification/frozen-spins/source-baseline.json":
    if command -v python3 >/dev/null 2>&1; then python3 scripts/capture_frozen_spins_source_identity.py --repo-root . --output "{{output}}"; else python scripts/capture_frozen_spins_source_identity.py --repo-root . --output "{{output}}"; fi

verify-frozen-spins-clean-source:
    if command -v python3 >/dev/null 2>&1; then python3 scripts/capture_frozen_spins_source_identity.py --repo-root . --output artifacts/qualification/frozen-spins/source-baseline.json --require-clean && python3 -m unittest scripts.test_capture_frozen_spins_source_identity -v; else python scripts/capture_frozen_spins_source_identity.py --repo-root . --output artifacts/qualification/frozen-spins/source-baseline.json --require-clean && python -m unittest scripts.test_capture_frozen_spins_source_identity -v; fi

verify-frozen-spins-authoring:
    if command -v python3 >/dev/null 2>&1; then python3 scripts/verify_frozen_spins_authoring.py; else python scripts/verify_frozen_spins_authoring.py; fi

verify-frozen-spins-qualification:
    just verify-frozen-spins-v1-scope
    just verify-frozen-spins-clean-source
    just verify-frozen-spins-authoring
    if command -v python3 >/dev/null 2>&1; then python3 -m unittest scripts.test_verify_frozen_spins_qualification -v && python3 scripts/verify_frozen_spins_qualification.py; else python -m unittest scripts.test_verify_frozen_spins_qualification -v && python scripts/verify_frozen_spins_qualification.py; fi

verify-mtj-v1-scope:
    if command -v python3 >/dev/null 2>&1; then python3 scripts/validate_mtj_v1_scope.py; else python scripts/validate_mtj_v1_scope.py; fi

capture-mtj-source-identity output="artifacts/qualification/mtj/source-baseline.json":
    if command -v python3 >/dev/null 2>&1; then python3 scripts/capture_mtj_source_identity.py --repo-root . --output "{{output}}"; else python scripts/capture_mtj_source_identity.py --repo-root . --output "{{output}}"; fi

verify-mtj-clean-source:
    if command -v python3 >/dev/null 2>&1; then python3 scripts/capture_mtj_source_identity.py --repo-root . --output artifacts/qualification/mtj/source-baseline.json --require-clean; else python scripts/capture_mtj_source_identity.py --repo-root . --output artifacts/qualification/mtj/source-baseline.json --require-clean; fi

# Scoped IEC A/B, uniform Ru, C03 spatial and C04 material gates. Use snapshot for development or a clean full revision.
verify-rkky-c04 source suite="all":
    @{{storage_python}} -B "{{repo_root}}/scripts/run_rkky_qualification.py" --source {{quote(source)}} --suite {{quote(suite)}}

verify-rkky-c03 source suite="all":
    @{{storage_python}} -B "{{repo_root}}/scripts/run_rkky_qualification.py" --source {{quote(source)}} --suite {{quote(suite)}}

verify-rkky-c source suite="all":
    @{{storage_python}} -B "{{repo_root}}/scripts/run_rkky_qualification.py" --source {{quote(source)}} --suite {{quote(suite)}}

verify-rkky-ab source suite="all":
    @{{storage_python}} -B "{{repo_root}}/scripts/run_rkky_qualification.py" --source {{quote(source)}} --suite {{quote(suite)}}

run-mtj-qualification backend_container frontend_container cuda_device="0":
    if command -v python3 >/dev/null 2>&1; then python3 scripts/run_mtj_qualification.py --repo-root . --backend-container "{{backend_container}}" --frontend-container "{{frontend_container}}" --cuda-device "{{cuda_device}}"; else python scripts/run_mtj_qualification.py --repo-root . --backend-container "{{backend_container}}" --frontend-container "{{frontend_container}}" --cuda-device "{{cuda_device}}"; fi

verify-mtj-qualification:
    just verify-mtj-v1-scope
    just verify-mtj-clean-source
    if command -v python3 >/dev/null 2>&1; then python3 -m unittest scripts.test_verify_mtj_qualification -v && python3 scripts/verify_mtj_qualification.py; else python -m unittest scripts.test_verify_mtj_qualification -v && python scripts/verify_mtj_qualification.py; fi

verify-fdm-gpu-m1-charge-native-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-charge"; mkdir -p "$build_dir"; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; uniform="$build_dir/fdm-gpu-m1-charge-uniform-v1.json"; layered="$build_dir/fdm-gpu-m1-charge-layered-v1.json"; snapshot="$build_dir/fdm-gpu-m1-charge-snapshot-v1.json"; mutation="$build_dir/fdm-gpu-m1-charge-boundary-mutation-v1.json"; transfer="$build_dir/fdm-gpu-m1-charge-transfer-audit-v1.json"; rm -f "$uniform" "$uniform.tmp" "$layered" "$layered.tmp" "$snapshot" "$snapshot.tmp" "$mutation" "$mutation.tmp" "$transfer" "$transfer.tmp"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_m1_charge_uniform_v1_contract fdm_gpu_m1_charge_layered_v1_contract fdm_gpu_m1_charge_snapshot_v1_contract fdm_gpu_m1_charge_boundary_mutation_v1_contract fdm_gpu_m1_charge_transfer_audit_v1_contract; FULLMAG_FDM_GPU_M1_CHARGE_EVIDENCE_PATH="$uniform.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_uniform_v1_contract"; FULLMAG_FDM_GPU_M1_CHARGE_LAYERED_EVIDENCE_PATH="$layered.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_layered_v1_contract"; FULLMAG_FDM_GPU_M1_CHARGE_SNAPSHOT_EVIDENCE_PATH="$snapshot.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_snapshot_v1_contract"; FULLMAG_FDM_GPU_M1_CHARGE_MUTATION_EVIDENCE_PATH="$mutation.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_boundary_mutation_v1_contract"; FULLMAG_FDM_GPU_M1_CHARGE_TRANSFER_AUDIT_EVIDENCE_PATH="$transfer.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_transfer_audit_v1_contract"; test -s "$uniform.tmp"; test -s "$layered.tmp"; test -s "$snapshot.tmp"; test -s "$mutation.tmp"; test -s "$transfer.tmp"; python3 -m json.tool "$uniform.tmp" >/dev/null; python3 -m json.tool "$layered.tmp" >/dev/null; python3 -m json.tool "$snapshot.tmp" >/dev/null; python3 -m json.tool "$mutation.tmp" >/dev/null; python3 -m json.tool "$transfer.tmp" >/dev/null; mv "$uniform.tmp" "$uniform"; mv "$layered.tmp" "$layered"; mv "$snapshot.tmp" "$snapshot"; mv "$mutation.tmp" "$mutation"; mv "$transfer.tmp" "$transfer"; python3 -m json.tool "$uniform"; python3 -m json.tool "$layered"; python3 -m json.tool "$snapshot"; python3 -m json.tool "$mutation"; python3 -m json.tool "$transfer"'

verify-fdm-gpu-public-charge-runtime:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir=/mnt/fullmag-zfn2-native/fdm-gpu-public-charge; native_dir="$build_dir/native"; cargo_home="$build_dir/cargo-home"; cargo_target="$build_dir/cargo-target"; output_dir="$build_dir/output"; mkdir -p "$build_dir" "$cargo_home" "$cargo_target" "$output_dir"; cmake -S native -B "$native_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$native_dir" --target fullmag_fdm; fdm_lib="$native_dir/backends/fdm"; CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" FULLMAG_FDM_LIB_DIR="$fdm_lib" cargo +nightly build -p fullmag-cli --features cuda; FULLMAG_FDM_EXECUTION=gpu FULLMAG_FDM_GPU_INDEX=0 FULLMAG_PYTHON=/usr/bin/python3 FULLMAG_FDM_LIB_DIR="$fdm_lib" LD_LIBRARY_PATH="$fdm_lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" "$cargo_target/debug/fullmag" examples/fdm_gpu_charge_public.py --backend fdm --headless --json --output-dir "$output_dir"; test -s "$output_dir"/metadata.json; python3 -m json.tool "$output_dir"/metadata.json >/dev/null; python3 scripts/verify_fdm_gpu_public_charge_output.py "$output_dir"'

verify-fdm-gpu-public-charge-zero-mean-runtime:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir=/mnt/fullmag-zfn2-native/fdm-gpu-public-charge-zero-mean; native_dir="$build_dir/native"; cargo_home="$build_dir/cargo-home"; cargo_target="$build_dir/cargo-target"; output_dir="$build_dir/output"; mkdir -p "$build_dir" "$cargo_home" "$cargo_target" "$output_dir"; cmake -S native -B "$native_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$native_dir" --target fullmag_fdm; fdm_lib="$native_dir/backends/fdm"; CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" FULLMAG_FDM_LIB_DIR="$fdm_lib" cargo +nightly build -p fullmag-cli --features cuda; FULLMAG_FDM_EXECUTION=gpu FULLMAG_FDM_GPU_INDEX=0 FULLMAG_PYTHON=/usr/bin/python3 FULLMAG_FDM_LIB_DIR="$fdm_lib" LD_LIBRARY_PATH="$fdm_lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" "$cargo_target/debug/fullmag" examples/fdm_gpu_charge_zero_mean_public.py --backend fdm --headless --json --output-dir "$output_dir"; test -s "$output_dir"/metadata.json; python3 -m json.tool "$output_dir"/metadata.json >/dev/null; python3 scripts/verify_fdm_gpu_public_charge_zero_mean_output.py "$output_dir"; python3 -c "import json; m=json.load(open(\"$output_dir/metadata.json\")); c=m[\"execution_provenance\"][\"charge_transport\"]; print(json.dumps(dict(device_uuid=c[\"device_uuid\"], cuda_runtime=c[\"cuda_runtime\"], cuda_driver=c[\"cuda_driver\"], build_digest=c[\"build_digest\"], iterations=c[\"iterations\"], algebraic_residual=c[\"algebraic_residual\"], physical_residual=c[\"physical_residual\"], component_balance=c[\"component_balance\"], electrode_balance=c[\"electrode_balance\"], gauge_policy=c[\"gauge_policy\"]), sort_keys=True))"; python3 -c "import json; print(json.dumps(json.load(open(\"$output_dir/fields/V_electric/step_000000.json\"))[\"values\"]))"; python3 -c "import json; print(json.dumps(json.load(open(\"$output_dir/fields/J_charge/step_000000.json\"))[\"values\"]))"'

verify-fdm-gpu-m1-charge-scalability-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -v /zfn2/mateuszz/git/fullmag/reports:/zfn2-reports \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir=/mnt/fullmag-zfn2-native/fdm-gpu-m1-charge; durable_dir=/zfn2-reports/fdm-gpu-m1-charge; mkdir -p "$build_dir" "$durable_dir"; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; evidence="$build_dir/fdm-gpu-m1-charge-scalability-v1.json"; durable="$durable_dir/fdm-gpu-m1-charge-scalability-v1.json"; source_commit="$(git rev-parse HEAD)"; source_digest="$(sha256sum backends/fdm/tests/gpu_m1_charge_scalability_v1_contract.cpp backends/fdm/CMakeLists.txt justfile | sha256sum | cut -d " " -f 1)"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_m1_charge_scalability_v1_contract; rm -f "$evidence" "$evidence.tmp" "$durable.tmp"; FULLMAG_SOURCE_COMMIT="$source_commit" FULLMAG_SOURCE_DIGEST="$source_digest" FULLMAG_FDM_GPU_M1_CHARGE_SCALABILITY_EVIDENCE_PATH="$evidence.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_charge_scalability_v1_contract"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; cp "$evidence" "$durable.tmp"; mv "$durable.tmp" "$durable"; sha256sum "$durable" > "$durable.sha256"; test -s "$durable.sha256"; python3 -m json.tool "$durable"'

verify-fdm-gpu-m1-charge-boundary-compute-sanitizer:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; command -v compute-sanitizer >/dev/null; build_dir=/mnt/fullmag-zfn2-native/fdm-gpu-m1-charge; mkdir -p "$build_dir"; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; evidence="$build_dir/fdm-gpu-m1-charge-boundary-compute-sanitizer-v1.json.tmp"; rm -f "$evidence"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_m1_charge_boundary_mutation_v1_contract; FULLMAG_FDM_GPU_M1_CHARGE_MUTATION_EVIDENCE_PATH="$evidence" compute-sanitizer --tool memcheck --error-exitcode=99 "$build_dir/backends/fdm/fdm_gpu_m1_charge_boundary_mutation_v1_contract"; test -s "$evidence"; python3 -m json.tool "$evidence" >/dev/null'

verify-fdm-gpu-m1-spin-native-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -v /zfn2/mateuszz/git/fullmag/reports:/zfn2-reports \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-spin"; evidence_dir=/zfn2-reports/fdm-gpu-m1-spin-public; mkdir -p "$build_dir" "$evidence_dir"; evidence="$build_dir/fdm-gpu-m1-spin-diffusion-she-v1.json"; public_evidence="$evidence_dir/fdm-gpu-m1-spin-public-v1.json"; rm -f "$evidence" "$evidence.tmp" "$public_evidence" "$public_evidence.tmp"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_m1_spin_memory_policy_contract fdm_gpu_m1_spin_diffusion_she_v1_contract fdm_gpu_m1_spin_operator_parity_v1_contract fdm_gpu_m1_spin_sparse_dispatch_v1_contract; "$build_dir/backends/fdm/fdm_gpu_m1_spin_memory_policy_contract"; FULLMAG_FDM_GPU_M1_SPIN_EVIDENCE_PATH="$evidence.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_spin_diffusion_she_v1_contract"; "$build_dir/backends/fdm/fdm_gpu_m1_spin_operator_parity_v1_contract"; FULLMAG_FDM_GPU_TRACE_STATIC_UPLOAD=1 FULLMAG_FDM_GPU_TRACE_SPIN_SOLVE=1 FULLMAG_FDM_GPU_M1_SPIN_PUBLIC_EVIDENCE_PATH="$public_evidence.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_spin_sparse_dispatch_v1_contract"; test -s "$evidence.tmp"; test -s "$public_evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; python3 -m json.tool "$public_evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; mv "$public_evidence.tmp" "$public_evidence"; python3 -m json.tool "$evidence"; python3 -m json.tool "$public_evidence"'

verify-fdm-gpu-m1-spin-observables-contract:
    COMPOSE_PROJECT_NAME="$(PYTHONPATH=scripts {{storage_python}} -B -c 'from docker_compose_identity import compose_source_identity; print(compose_source_identity(".")["project_name"])')" \
      docker compose --profile fem-gpu run --rm --no-deps \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="$FULLMAG_BUILD_ROOT/fdm-gpu-m1-spin-observables"; mkdir -p "$build_dir" "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake --fresh -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_transport_layout_abi_v1_c11_contract fdm_gpu_m1_spin_operator_parity_v1_contract; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$build_dir/cargo-home" CARGO_TARGET_DIR="$build_dir/cargo-target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys gpu_transport_abi_v1::tests -- --nocapture; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure -R "^fdm_gpu_transport_layout_abi_v1_c11_contract$"; "$build_dir/backends/fdm/fdm_gpu_m1_spin_operator_parity_v1_contract"'

verify-fdm-gpu-m1-transport-llg-native-contract:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-transport-llg"; mkdir -p "$build_dir/cargo-home" "$build_dir/cargo-target"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_transport_layout_abi_v1_c11_contract fdm_gpu_m1_transport_llg_stage_v1_contract fdm_gpu_m1_spin_operator_parity_v1_contract; LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "$build_dir/backends/fdm/fdm_gpu_m1_transport_llg_stage_v1_contract"; "$build_dir/backends/fdm/fdm_gpu_m1_spin_operator_parity_v1_contract"; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure -R "^fdm_gpu_transport_layout_abi_v1_c11_contract$"; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$build_dir/cargo-home" CARGO_TARGET_DIR="$build_dir/cargo-target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys -- --nocapture'

verify-fdm-gpu-m1-transport-llg-lifecycle-contract: verify-fdm-gpu-m1-transport-llg-native-contract
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-transport-llg"; export FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$build_dir/cargo-home" CARGO_TARGET_DIR="$build_dir/cargo-target" CARGO_INCREMENTAL=0; cargo test -p fullmag-runner --features cuda checkpoint_ -- --nocapture; cargo test -p fullmag-runner --features cuda accepted_charge_snapshot_materializes_the_exact_public_llg_binding -- --nocapture; cargo test -p fullmag-runner --features cuda accepted_bound_llg_step_enables_readback_without_a_second_spin_solve -- --nocapture; cargo test -p fullmag-runner --features cuda accepted_face_fields_are_reconstructed_at_cells_with_canonical_component_order -- --nocapture; cargo test -p fullmag-runner --features cuda public_gpu_m1_dispatch_ -- --nocapture; cargo test -p fullmag-runner --features cuda fdm::gpu::cuda::route::tests -- --nocapture; cargo test -p fullmag-runner --features cuda artifact_pipeline::tests::zarr_writer_preserves_regular_transport_snapshot_shape_and_soa_order -- --exact --nocapture; cargo test -p fullmag-runner --features cuda telemetry_tests -- --nocapture'

verify-fdm-gpu-m1-transport-llg-compute-sanitizer: verify-fdm-gpu-m1-transport-llg-lifecycle-contract
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      fem-gpu bash -lc 'set -euo pipefail; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-transport-llg"; command -v compute-sanitizer >/dev/null; export LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; compute-sanitizer --tool memcheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_gpu_m1_transport_llg_stage_v1_contract"; compute-sanitizer --tool memcheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_gpu_m1_spin_operator_parity_v1_contract"; compute-sanitizer --tool synccheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_gpu_m1_transport_llg_stage_v1_contract"; compute-sanitizer --tool synccheck --error-exitcode 99 "$build_dir/backends/fdm/fdm_gpu_m1_spin_operator_parity_v1_contract"'

verify-fdm-gpu-m1-transport-llg-sanitizer: verify-fdm-gpu-m1-transport-llg-compute-sanitizer

verify-fdm-gpu-m1-spin-sparse-performance-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      -v "${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}:${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}" \
      -v /zfn2/mateuszz/git/fullmag/reports:/zfn2-reports \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:-/mnt/fullmag-zfn2-native}/fdm-gpu-m1-spin-sparse-performance"; evidence_dir=/zfn2-reports/fdm-gpu-m1-spin-sparse-performance; mkdir -p "$build_dir" "$evidence_dir"; evidence="$evidence_dir/fdm-gpu-m1-spin-sparse-performance-v1.json"; rm -f "$evidence" "$evidence.tmp"; cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_gpu_m1_spin_sparse_performance_v1_contract; FULLMAG_FDM_GPU_M1_PERFORMANCE_EVIDENCE_PATH="$evidence.tmp" "$build_dir/backends/fdm/fdm_gpu_m1_spin_sparse_performance_v1_contract"; test -s "$evidence.tmp"; python3 -m json.tool "$evidence.tmp" >/dev/null; mv "$evidence.tmp" "$evidence"; python3 -m json.tool "$evidence"'

verify-fdm-cpu-oersted-open-fft-native-contract:
    docker compose run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-cpu bash -lc 'cd /workspace && build_dir=/mnt/fullmag-zfn2-native/fdm-cpu-oersted-open-fft && cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fdm_cpu_oersted_fft_open_contract && ctest --test-dir "$build_dir/backends/fdm" --verbose -R "^fdm_cpu_oersted_fft_open_contract$"'

verify-fdm-cpu-m1-oersted-public-runtime-contract:
    source_files="native/include/fullmag_fdm.h backends/fdm/api/cpu_oersted_fft_v1.cpp backends/fdm/tests/cpu_oersted_fft_public_abi_contract.cpp crates/fullmag-fdm-sys/src/lib.rs backends/fdm/include/fullmag/fdm/cpu/oersted_fft_open_v1.hpp backends/fdm/cpu/interactions/oersted/fft_open_v1.cpp backends/fdm/cpu/interactions/oersted/digest_v1.cpp backends/fdm/cpu/interactions/oersted/cell_integrated_kernel_v1.cpp"; source_digest="$(sha256sum $source_files | sha256sum | cut -d " " -f 1)"; docker compose run --rm --no-deps \
      -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_FDM_CPU_OERSTED_PUBLIC_SOURCE_DIGEST="sha256:$source_digest" \
      fem-cpu bash -lc 'set -euo pipefail; cd /workspace; build_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-oersted-public; cargo_home="$build_dir/cargo-home"; cargo_target="$build_dir/cargo-target"; stage=/workspace/.fullmag/verification/fdm-cpu-m1-oersted-public; evidence="$stage/fdm-cpu-m1-oersted-public-binding-v1.json.tmp"; mkdir -p "$cargo_home" "$cargo_target" "$stage"; rm -f "$evidence" "$stage/fdm-cpu-m1-oersted-public-binding-v1.json" "$stage/fdm_cpu_oersted_fft_public_abi_contract" "$stage"/libfullmag_fdm.so*; cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fullmag_fdm fdm_cpu_transport_abi_v1_contract fdm_cpu_oersted_fft_public_abi_contract; FULLMAG_FDM_CPU_OERSTED_PUBLIC_EVIDENCE_PATH="$evidence" "$build_dir/backends/fdm/fdm_cpu_oersted_fft_public_abi_contract"; test -s "$evidence"; python3 -m json.tool "$evidence" >/dev/null; mv "$evidence" "$stage/fdm-cpu-m1-oersted-public-binding-v1.json"; ctest --test-dir "$build_dir/backends/fdm" --output-on-failure -R "^fdm_cpu_(transport_abi_v1|oersted_fft_public_abi)_contract$"; nm -D "$build_dir/backends/fdm/libfullmag_fdm.so" | grep -E "fullmag_fdm_cpu_(transport_is_available|charge_solve|steady_spin_solve|charge_result_destroy|oersted_(abi_layout_get|abi_layout_manifest_get|solve))_v1"; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys tests::cpu_transport_abi_layout_manifest_matches_every_rust_record_field -- --exact --nocapture; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-fdm-sys tests::cpu_oersted_append_only_layout_matches_native_manifest -- --exact --nocapture; FULLMAG_FDM_LIB_DIR="$build_dir/backends/fdm" LD_LIBRARY_PATH="$build_dir/backends/fdm${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_HOME="$cargo_home" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --features fdm-native-cpu --test native_m1_v1_public_e2e public_closed_loop_source_cut_publishes_nonzero_oersted_artifact -- --nocapture; python3 -m unittest scripts.test_dynamic_current_oersted_contract_docs.DynamicCurrentOerstedContractDocsTests.test_fdm_cpu_public_binding_scope_includes_positive_closed_geometry; cp "$build_dir/backends/fdm/fdm_cpu_oersted_fft_public_abi_contract" "$stage/"; cp -L "$build_dir/backends/fdm"/libfullmag_fdm.so* "$stage/"'
    durable_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-oersted-public; stage=.fullmag/verification/fdm-cpu-m1-oersted-public; install -d -m 0755 "$durable_dir"; install -m 0644 "$stage/fdm-cpu-m1-oersted-public-binding-v1.json" "$durable_dir/"; install -m 0755 "$stage/fdm_cpu_oersted_fft_public_abi_contract" "$durable_dir/"; install -m 0755 "$stage"/libfullmag_fdm.so* "$durable_dir/"
    source_files="native/include/fullmag_fdm.h backends/fdm/api/cpu_oersted_fft_v1.cpp backends/fdm/tests/cpu_oersted_fft_public_abi_contract.cpp crates/fullmag-fdm-sys/src/lib.rs backends/fdm/include/fullmag/fdm/cpu/oersted_fft_open_v1.hpp backends/fdm/cpu/interactions/oersted/fft_open_v1.cpp backends/fdm/cpu/interactions/oersted/digest_v1.cpp backends/fdm/cpu/interactions/oersted/cell_integrated_kernel_v1.cpp"; source_digest="sha256:$(sha256sum $source_files | sha256sum | cut -d " " -f 1)"; durable_dir=/mnt/fullmag-zfn2-native/fdm-cpu-m1-oersted-public; evidence="$durable_dir/fdm-cpu-m1-oersted-public-binding-v1.json"; test -s "$evidence"; python3 -m json.tool "$evidence"; python3 -c 'import json,sys; evidence=json.load(open(sys.argv[1], encoding="utf-8")); assert evidence["source_digest"] == sys.argv[2], (evidence["source_digest"], sys.argv[2])' "$evidence" "$source_digest"; LD_LIBRARY_PATH="$durable_dir${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" "$durable_dir/fdm_cpu_oersted_fft_public_abi_contract"; sha256sum "$evidence" "$durable_dir/fdm_cpu_oersted_fft_public_abi_contract" "$durable_dir"/libfullmag_fdm.so*; findmnt -T "$evidence" -o TARGET,SOURCE,FSTYPE,OPTIONS

verify-fem-regional-field-drive-contract:
    docker compose --profile fem-gpu run --rm \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake -E rm -f ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_zeeman_contract ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_state_io_contract ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_step_metrics_contract && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_zeeman_contract fem_state_io_contract fem_step_metrics_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_zeeman_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_state_io_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_step_metrics_contract'

verify-fem-regional-field-drive-rk-time-convergence:
    just ensure-python
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/fem-regional-field-drive-rk-time-convergence
    mkdir -p .fullmag/reports/fem-regional-field-drive-rk-time-convergence
    for integrator in heun rk4 rk23 rk45; do \
      for dt in 4e-13 2e-13 1e-13 5e-14; do \
        output=".fullmag/reports/fem-regional-field-drive-rk-time-convergence/${integrator}-${dt}"; \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION=cpu FULLMAG_RK_INTEGRATOR="$integrator" FULLMAG_RK_DT_S="$dt" FULLMAG_DRIVE_FREQUENCY_HZ=100e9 \
          '{{gpu_runtime_bin}}' examples/fem_regional_field_drive_manufactured.py --backend fem --headless --json --output-dir "$output"; \
      done; \
    done
    FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION=cpu FULLMAG_RK_INTEGRATOR=rk23 FULLMAG_RK_DT_S=3e-13 FULLMAG_DRIVE_WAVEFORM=pulse \
      '{{gpu_runtime_bin}}' examples/fem_regional_field_drive_manufactured.py --backend fem --headless --json --output-dir .fullmag/reports/fem-regional-field-drive-rk-time-convergence/event
    python3 scripts/collect_fem_regional_field_drive_rk_order.py \
      --run heun:4e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/heun-4e-13 --run heun:2e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/heun-2e-13 --run heun:1e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/heun-1e-13 --run heun:5e-14:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/heun-5e-14 \
      --run rk4:4e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk4-4e-13 --run rk4:2e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk4-2e-13 --run rk4:1e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk4-1e-13 --run rk4:5e-14:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk4-5e-14 \
      --run rk23:4e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk23-4e-13 --run rk23:2e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk23-2e-13 --run rk23:1e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk23-1e-13 --run rk23:5e-14:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk23-5e-14 \
      --run rk45:4e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk45-4e-13 --run rk45:2e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk45-2e-13 --run rk45:1e-13:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk45-1e-13 --run rk45:5e-14:.fullmag/reports/fem-regional-field-drive-rk-time-convergence/rk45-5e-14 \
      --event-run .fullmag/reports/fem-regional-field-drive-rk-time-convergence/event --output .fullmag/reports/fem-regional-field-drive-rk-time-convergence/summary.json
    python3 scripts/validate_fem_regional_field_drive_rk_order.py .fullmag/reports/fem-regional-field-drive-rk-time-convergence/summary.json

verify-fem-regional-field-drive-cpu-gpu-parity-runtime:
    just ensure-python
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity
    mkdir -p .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity
    FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION=cpu FULLMAG_RK_INTEGRATOR=rk4 FULLMAG_RK_DT_S=1e-14 \
      '{{gpu_runtime_bin}}' examples/fem_regional_field_drive_manufactured.py --backend fem --headless --json --output-dir .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity/cpu
    FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION=gpu FULLMAG_FEM_MFEM_DEVICE=cuda FULLMAG_RK_INTEGRATOR=rk4 FULLMAG_RK_DT_S=1e-14 \
      '{{gpu_runtime_bin}}' examples/fem_regional_field_drive_manufactured.py --backend fem --headless --json --output-dir .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity/gpu
    python3 scripts/validate_fem_regional_field_drive_cpu_gpu_parity.py --cpu .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity/cpu --gpu .fullmag/reports/fem-regional-field-drive-cpu-gpu-parity/gpu

verify-fem-periodic-antidot-gamma-pulse-runtime:
    just ensure-python
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/fem-periodic-antidot-gamma-pulse
    mkdir -p .fullmag/reports/fem-periodic-antidot-gamma-pulse
    for variant in baseline half-dt refined double-amplitude zero-amplitude gpu; do \
      device=cpu; dt=1e-13; mesh_scale=2; amplitude=1e-3; \
      case "$variant" in half-dt) dt=5e-14 ;; refined) mesh_scale=1.5 ;; double-amplitude) amplitude=2e-3 ;; zero-amplitude) amplitude=0 ;; gpu) device=gpu ;; esac; \
      FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION="$device" FULLMAG_FEM_MFEM_DEVICE="$([ "$device" = gpu ] && echo cuda || echo cpu)" FULLMAG_GMSH_THREADS=1 \
        FULLMAG_GAMMA_CELL_M=8e-8 FULLMAG_GAMMA_THICKNESS_M=8e-9 FULLMAG_GAMMA_HOLE_RADIUS_M=1e-8 \
        FULLMAG_GAMMA_DT_S="$dt" FULLMAG_GAMMA_SAMPLE_DT_S=5e-13 FULLMAG_GAMMA_UNTIL_S=1e-10 FULLMAG_GAMMA_T0_S=1e-11 \
        FULLMAG_GAMMA_AMPLITUDE_B_T="$amplitude" FULLMAG_GAMMA_RELAX_STEPS=500 FULLMAG_GAMMA_MESH_SCALE="$mesh_scale" \
        '{{gpu_runtime_bin}}' examples/fem_periodic_antidot_time_domain_gamma.py --backend fem --headless --json --output-dir ".fullmag/reports/fem-periodic-antidot-gamma-pulse/$variant"; \
    done
    python3 scripts/validate_fem_periodic_antidot_gamma_spectrum.py \
      .fullmag/reports/fem-periodic-antidot-gamma-pulse/baseline/analysis/spin_wave_response.gamma.v1.json \
      --half-dt .fullmag/reports/fem-periodic-antidot-gamma-pulse/half-dt/analysis/spin_wave_response.gamma.v1.json \
      --refined-mesh .fullmag/reports/fem-periodic-antidot-gamma-pulse/refined/analysis/spin_wave_response.gamma.v1.json \
      --double-amplitude .fullmag/reports/fem-periodic-antidot-gamma-pulse/double-amplitude/analysis/spin_wave_response.gamma.v1.json \
      --zero-amplitude .fullmag/reports/fem-periodic-antidot-gamma-pulse/zero-amplitude/analysis/spin_wave_response.gamma.v1.json \
      --gpu .fullmag/reports/fem-periodic-antidot-gamma-pulse/gpu/analysis/spin_wave_response.gamma.v1.json

verify-fem-antidot-waveguide-finite-k-runtime:
    just ensure-python
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/fem-antidot-waveguide-finite-k
    mkdir -p .fullmag/reports/fem-antidot-waveguide-finite-k
    for variant in baseline half-dt half-dx double-length gpu; do \
      device=cpu; dt=2e-13; mesh_scale=2; length=4e-7; probes=16; \
      case "$variant" in half-dt) dt=1e-13 ;; half-dx) mesh_scale=1 ;; double-length) length=8e-7; probes=32 ;; gpu) device=gpu ;; esac; \
      FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FEM_EXECUTION="$device" FULLMAG_FEM_MFEM_DEVICE="$([ "$device" = gpu ] && echo cuda || echo cpu)" \
        FULLMAG_FINITE_K_LENGTH_M="$length" FULLMAG_FINITE_K_WIDTH_M=8e-8 FULLMAG_FINITE_K_THICKNESS_M=8e-9 FULLMAG_FINITE_K_ABSORBER_M=6e-8 \
        FULLMAG_FINITE_K_DT_S="$dt" FULLMAG_FINITE_K_SAMPLE_DT_S=1e-12 FULLMAG_FINITE_K_UNTIL_S=2e-11 FULLMAG_FINITE_K_T0_S=5e-12 \
        FULLMAG_FINITE_K_PROBE_COUNT="$probes" FULLMAG_FINITE_K_RELAX_STEPS=4 FULLMAG_FINITE_K_MESH_SCALE="$mesh_scale" \
        '{{gpu_runtime_bin}}' examples/fem_antidot_waveguide_time_domain_finite_k.py --backend fem --headless --json --output-dir ".fullmag/reports/fem-antidot-waveguide-finite-k/$variant"; \
    done
    python3 scripts/validate_fem_antidot_waveguide_dynamic_structure_factor.py \
      .fullmag/reports/fem-antidot-waveguide-finite-k/baseline/analysis/dynamic_structure_factor.1d.v1.json \
      --half-dt .fullmag/reports/fem-antidot-waveguide-finite-k/half-dt/analysis/dynamic_structure_factor.1d.v1.json \
      --half-dx .fullmag/reports/fem-antidot-waveguide-finite-k/half-dx/analysis/dynamic_structure_factor.1d.v1.json \
      --double-length .fullmag/reports/fem-antidot-waveguide-finite-k/double-length/analysis/dynamic_structure_factor.1d.v1.json \
      --gpu .fullmag/reports/fem-antidot-waveguide-finite-k/gpu/analysis/dynamic_structure_factor.1d.v1.json

# Oersted OE-T0/OE-F1/OE-F2 prerequisite: managed MFEM/hypre CPU-only lane.
# Each entrypoint selects the unprofiled fem-cpu service and the in-container
# runner audits source configuration, CMakeCache and dependency link closure
# before invoking any Fullmag native build target.
verify-fem-steady-transport-cpu-only-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh steady-transport

verify-fem-steady-transport-rt0-cpu-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh steady-transport-rt0

# Stage-consistency gate for the physically invariant one-way closed source.
# The managed runner tests exercise exact-key reuse plus checkpoint/rollback
# around a changed stage identity.  The native CPU RK callback transaction is
# covered by verify-fem-time-domain-cpu-only-contract; magnetization-dependent
# transport binding, M2, and external-lead coupling remain fail-closed.
verify-fem-steady-transport-stage-cache-contract:
    docker compose --profile fem-gpu run --rm \
        fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport-stage-cache CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::stage_cache::tests -- --nocapture'

# Public Rust adapter -> append-only C ABI -> MFEM RT0 coupled volumetric
# external-lead solve.  This is intentionally separate from the native-only
# conservative-current-view contract so the public buffer/identity mapping is
# exercised as part of the managed proof.
verify-fem-steady-transport-external-lead-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-steady-transport-external-lead && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::external_lead_public_rt0_adapter_solves_one_coupled_volumetric_circuit -- --exact --nocapture'

# Stage callback proof for the same coupled volumetric external-lead fixture:
# RT0 solve -> OE-F1 field reconstruction -> accepted callback observation.
verify-fem-stage-oersted-external-lead-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-steady-transport-external-lead && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::stage_oersted::tests::external_lead_stage_callback_solves_oersted_and_commits_observation -- --exact --nocapture'

# Full native CPU step with the external-lead Oersted provider installed on
# the backend: callback cadence is driven by the real RK integrator.
verify-fem-llg-external-lead-oersted-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-steady-transport-external-lead && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_external_lead_oersted_callback_advances_one_cpu_llg_step -- --exact --nocapture'

# Adaptive RK23 proof that a rejected native attempt rolls the external-lead
# callback back before the accepted retry is committed.
verify-fem-adaptive-retry-external-lead-oersted-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-steady-transport-external-lead && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_external_lead_oersted_callback_rolls_back_rejected_adaptive_attempt -- --exact --nocapture'

# Callback cadence coverage for every native explicit RK integrator supported
# by the FEM plan: fixed Heun/RK4 and adaptive RK23/RK45.
verify-fem-rk-family-external-lead-oersted-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-steady-transport-external-lead && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_external_lead_oersted_callback_covers_all_explicit_rk_integrators -- --exact --nocapture'

# One reciprocal FEM M2 solve per exact native RK stage, shared by the direct
# transport torque and solved-current Oersted callbacks.
verify-fem-reciprocal-m2-oersted-shared-stage-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-reciprocal-m2-oersted && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_reciprocal_m2_shares_one_stage_solve_for_torque_and_oersted -- --exact --nocapture'

# Adaptive RK23 rejection must roll back both ABI adapters before a shared M2
# torque/Oersted retry is accepted.
verify-fem-reciprocal-m2-oersted-adaptive-retry-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-reciprocal-m2-oersted && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_reciprocal_m2_rolls_back_both_callbacks_before_shared_retry -- --exact --nocapture'

# Three-step shared torque/Oersted trajectories for every explicit native FEM
# RK integrator: fixed Heun/RK4 and adaptive RK23/RK45.
verify-fem-reciprocal-m2-oersted-rk-family-cpu-contract:
    docker compose --profile fem-gpu run --rm \
        -v /mnt/fullmag-zfn2-native:/mnt/fullmag-zfn2-native \
        fem-gpu bash -lc 'cd /workspace && durable=/mnt/fullmag-zfn2-native/fem-reciprocal-m2-oersted && mkdir -p "$durable/cargo-home" "$durable/cargo-target" && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_HOME="$durable/cargo-home" CARGO_TARGET_DIR="$durable/cargo-target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_reciprocal_m2_shares_source_across_all_explicit_rk_integrators -- --exact --nocapture'

# Full public Python -> managed FEM CPU -> artifact proof for the volumetric
# external-lead Oersted fixture. Every run gets a durable unique root on /zfn2.
verify-fem-external-lead-oersted-public-cpu-runtime:
    run_parent=/zfn2/mateuszz/git/fullmag/reports/fem-external-lead-oersted-public; \
      mkdir -p "$run_parent"; \
      run_root="$(mktemp -d "$run_parent/run.XXXXXXXX")"; \
      set -o pipefail; \
      just fem-managed-headless cpu examples/fem_external_lead_oersted_public.py "$run_root/artifacts" | tee "$run_root/runtime.log"; \
      python3 scripts/validate_fem_external_lead_oersted_runtime.py "$run_root/runtime.log" --output "$run_root/qualification.json"; \
      echo "qualified external-lead runtime: $run_root"

verify-fem-time-domain-cpu-only-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh time-domain

verify-fem-oersted-oet0-cpu-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh oersted-oet0

verify-antenna-contracts group="all":
    {{storage_python}} scripts/verify_antenna_contracts.py {{quote(group)}}

# Interpreted cold-reader checks only; never compiles native tests or solves fields.
verify-antenna-field-reader:
    {{storage_python}} "{{repo_root}}/scripts/verify_antenna_field_reader.py" --repo-root "{{repo_root}}"

verify-fem-oersted-oet0-tsan-cpu-contract:
    docker compose build fem-cpu-tsan
    docker compose run --rm --no-deps fem-cpu-tsan ./scripts/run_fem_cpu_only_contract.sh oersted-oet0-tsan

verify-fem-oersted-oef1-cpu-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh oersted-oef1

# Reuse the audited OE-F1 CPU build for the retained DTQ Rust/FFI gate.
verify-fem-retained-dtq-rust-cpu-contract:
    docker compose run --rm --no-deps fem-cpu bash ./scripts/ci/run_retained_dtq_rust_contract.sh

verify-fem-oersted-oef2-cpu-contract:
    docker compose build fem-cpu
    docker compose run --rm --no-deps fem-cpu ./scripts/run_fem_cpu_only_contract.sh oersted-oef2

verify-fem-stt-native-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_stt_contract fem_cuda_slonczewski_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_stt_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_slonczewski_contract && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt cargo test -p fullmag-fem-sys versioned_stt_extension_is_append_only_after_legacy_plan_prefix && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu dispatch::tests::auto_fem_canonical_slonczewski_v2_remains_gpu_eligible -- --exact && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu dispatch::tests::strict_fem_canonical_slonczewski_v2_reaches_native_runtime_validation -- --exact && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_slonczewski_step_matches_independent_si_reference_when_mfem_stack_is_available -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_canonical_slonczewski_fixed_trajectory_parity_when_mfem_stack_is_available -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_canonical_slonczewski_has_bounded_current_scaling_when_mfem_stack_is_available -- --exact --nocapture'
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-stt-runner cargo test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_slonczewski_matches_fdm_reference_in_common_limit_when_mfem_stack_is_available -- --exact --nocapture'

verify-fem-prescribed-sot-native-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem fem_stt_contract fem_cuda_sot_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_stt_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_sot_contract && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_step_matches_independent_si_reference_when_mfem_stack_is_available -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_gpu_step_matches_independent_si_reference_when_mfem_stack_is_available -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_stage_time_envelope_matches_si_reference_on_cpu -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_stage_time_envelope_matches_si_reference_on_gpu -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_pulse_clips_steps_at_envelope_knots -- --exact --nocapture && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-prescribed-sot-runner CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_pulse_clips_steps_at_envelope_knots_on_gpu -- --exact --nocapture'

# Focused FEM CPU RK atomicity gate for a prescribed SOT pulse.  It is kept
# separate from the broad source-inventory gate so unrelated dirty-worktree
# changes cannot hide the rollback/event-knot result.
verify-fem-rk-sot-rollback-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_rk_explicit_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_rk_explicit_contract'

# Focused one-cell FDM versus exchange-free multi-node FEM prescribed-SOT
# common-limit gate.  It shares the exact signed descriptor and SI units.
verify-fem-prescribed-sot-common-limit-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-sot-common-limit CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_matches_fdm_reference_in_common_limit_when_mfem_stack_is_available -- --exact --nocapture'

# Focused bounded eight-step FEM CPU versus CUDA prescribed-SOT trajectory gate.
# CPU and GPU consume the same mesh, descriptor, mask, and fixed Heun dt.
verify-fem-prescribed-sot-trajectory-parity-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-sot-trajectory CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_fixed_trajectory_cpu_gpu_parity_when_mfem_stack_is_available -- --exact --nocapture'

# Focused bounded prescribed-SOT parity across every fixed-step FEM RK tableau.
verify-fem-prescribed-sot-integrator-parity-contract:
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-sot-integrators CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-gpu native_fem::tests::native_fem_prescribed_sot_cpu_gpu_integrator_parity_when_mfem_stack_is_available -- --exact --nocapture'

# M1.3 transparent-interface conforming-H1 FEM charge/spin CPU oracle.
verify-fem-steady-transport-native-contract:
    just verify-fem-steady-transport-critical-remediation
    POSTGRES_PASSWORD=contract-only MINIO_ROOT_USER=contract-only MINIO_ROOT_PASSWORD=contract-only docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu dispatch::tests::steady_transport_component_schedule_is_rejected_before_execution -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::fem_boundary_partitions_require_coverage_and_reject_conflicts -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-api router_v2::handlers::data::field_resolution::strict_json_tests::strict_flat_field_values_reject_non_numbers_nulls_and_nested_arrays -- --exact'
    POSTGRES_PASSWORD=contract-only MINIO_ROOT_USER=contract-only MINIO_ROOT_PASSWORD=contract-only docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_steady_transport_contract fem_steady_transport_abi_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_steady_transport_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_steady_transport_abi_contract && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-fem-sys steady_transport_v1_request_and_result_are_self_describing_and_append_only && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-quantities catalog::tests::steady_transport_outputs_have_canonical_quantity_metadata -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::resolves_canonical_fem_descriptor_without_hidden_defaults -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::fem_v1_rejects_incompatible_charge_and_spin_linear_policies -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::fem_v1_requires_strict_execution_mode -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::fem_mapping_rejects_gpu_mixing_and_unimplemented_stage_coupling -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::canonical_descriptor_materializes_exact_solver_policy_and_provenance -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::contradictory_resolved_descriptor_fails_before_native_call -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::resolved_descriptor_mutations_fail_closed_by_contradiction_class -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::resolved_descriptor_mesh_masks_and_boundary_attributes_fail_closed -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::canonical_current_source_duplicates_and_mutations_fail_preflight -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::multiple_transport_modules_fail_before_native_execution -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu dispatch::tests::normalized_runtime_markers_reject_short_and_long_marker_vectors -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::preflight_rejects_short_and_long_element_marker_vectors_before_ffi -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::native_result_publishes_canonical_transport_quantity_fields -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu artifact_pipeline::tests::recorder_streams_transport_scalar_vector_and_tensor_fields -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu dispatch::tests::steady_transport_outputs_are_satisfied_by_the_steady_publisher -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu dispatch::tests::non_streaming_fem_dispatch_retains_scheduled_transport_fields -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu tests::public_fem_dispatch_streams_transport_quantity_artifacts -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-api router_v2::tests::v2_field_data_plane_reads_transport_scalar_vector_and_tensor_snapshots -- --exact && FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo check -p fullmag-runner --features fem-gpu && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::direct_she_common_si_limit_matches_fdm_and_fem_reference_profiles -- --exact --nocapture'

# Bounded reference slice: solved FEM Ohmic current -> regularized tet4
# midpoint Biot--Savart field.  This gate is intentionally separate from the
# canonical OE-T0/OE-F1/OE-F2 promotion gates.
verify-fem-solved-current-oersted-reference:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solved-current-oersted cargo test -p fullmag-plan oersted -- --nocapture && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solved-current-oersted cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::solved_current_midpoint_biot_savart_is_finite_and_reverses_with_current -- --exact --nocapture && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-solved-current-oersted cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::solved_current_oersted_identity_digests_are_stable_and_source_bound -- --exact --nocapture'

# Focused nontrivial reciprocal-M2 constitutive oracle.  The managed container
# builds the native ABI contract and checks an affine cube fixture with known
# charge and spin currents; it is intentionally separate from the broad M1
# transport gate so a zero-gradient smoke cannot mask a sign/factor regression.
verify-fem-steady-transport-m2-affine-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_steady_transport_abi_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_steady_transport_abi_contract'

# Append-only standalone FEM H1/P1 one-way charge ABI.  The contract proves an
# affine bar, current sign/linearity, fail-closed validation, Rust layout, and
# that runner dispatch never enters the spin solve for a charge-only plan.
verify-fem-charge-transport-abi-contract:
    host_native_root="${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-}"; \
      if [ -z "$host_native_root" ] && [ "${FULLMAG_STORAGE_PROFILE:-}" = "windows-native" ]; then host_native_root="${FULLMAG_BUILD_ROOT:?missing managed Windows build root}"; fi; \
      if [ -z "$host_native_root" ]; then host_native_root="/mnt/fullmag-zfn2-native"; fi; \
      docker compose --profile fem-gpu run --rm --no-deps -T --interactive=false \
      -v "$host_native_root:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:?missing managed native root}/fem-charge-abi"; native_dir="$build_dir/native"; cargo_home="$build_dir/cargo-home"; cargo_target="$build_dir/cargo-target"; mkdir -p "$build_dir" "$cargo_home" "$cargo_target"; cmake -S native -B "$native_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$native_dir" --target fem_charge_transport_abi_contract; export FULLMAG_FEM_LIB_DIR="$native_dir/backends/fem"; export LD_LIBRARY_PATH="$FULLMAG_FEM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$cargo_home"; export CARGO_TARGET_DIR="$cargo_target"; export CARGO_INCREMENTAL=0; "$native_dir/backends/fem/fem_charge_transport_abi_contract"; cargo test -p fullmag-fem-sys tests::charge_transport_v1_layout_is_versioned_and_stable -- --exact; cargo test -p fullmag-runner --features fem-gpu native_fem::charge_transport::tests::charge_only_runtime_source_never_invokes_spin_solve -- --exact; cargo test -p fullmag-runner --features fem-gpu native_fem::charge_transport::tests::antenna_port_current_requires_balance_and_authored_branch_split -- --exact; cargo test -p fullmag-runner --features fem-gpu native_fem::charge_transport::tests::charge_only_runner_executes_native_affine_tetra_without_spin -- --exact --nocapture; cargo test -p fullmag-runner --features fem-gpu dispatch::tests::charge_and_spin_transport_bundles_add_oersted_without_losing_artifacts -- --exact'

# Preprojected antenna H_per_A basis is copied into the established regional
# Zeeman runtime and evaluated at exact CPU/GPU RK stage time.
verify-fem-solved-antenna-drive-contract:
    host_native_root="${FULLMAG_MANAGED_NATIVE_HOST_ROOT:-}"; \
      if [ -z "$host_native_root" ] && [ "${FULLMAG_STORAGE_PROFILE:-}" = "windows-native" ]; then host_native_root="${FULLMAG_BUILD_ROOT:?missing managed Windows build root}"; fi; \
      if [ -z "$host_native_root" ]; then host_native_root="/mnt/fullmag-zfn2-native"; fi; \
      docker compose --profile fem-gpu run --rm --no-deps -T --interactive=false \
      -v "$host_native_root:/mnt/fullmag-zfn2-native" \
      -e FULLMAG_MANAGED_NATIVE_ROOT="/mnt/fullmag-zfn2-native" \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; build_dir="${FULLMAG_MANAGED_NATIVE_ROOT:?missing managed native root}/fem-charge-abi"; native_dir="$build_dir/native"; cargo_home="$build_dir/cargo-home"; cargo_target="$build_dir/cargo-target"; mkdir -p "$build_dir" "$cargo_home" "$cargo_target"; cmake -S native -B "$native_dir" -DCMAKE_CUDA_ARCHITECTURES="$FULLMAG_CUDA_ARCHITECTURES" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$native_dir" --target fem_zeeman_contract; export FULLMAG_FEM_LIB_DIR="$native_dir/backends/fem"; export LD_LIBRARY_PATH="$FULLMAG_FEM_LIB_DIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"; export CARGO_HOME="$cargo_home"; export CARGO_TARGET_DIR="$cargo_target"; export CARGO_INCREMENTAL=0; "$native_dir/backends/fem/fem_zeeman_contract"; cargo test -p fullmag-fem-sys tests::regional_field_drive_ffi_layout_matches_native_runtime -- --exact; cargo test -p fullmag-runner --features fem-gpu native_fem::tests::native_pack_materializes_solved_antenna_as_preprojected_per_ampere_basis -- --exact'

# Focused bounded reciprocal-M2 mesh-convergence oracle.  It uses three
# conforming MFEM tetrahedral resolutions and finite spin-flip, so an affine
# single-grid smoke cannot hide a spatial discretization error.
verify-fem-steady-transport-m2-convergence-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_steady_transport_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_steady_transport_contract'

verify-fem-steady-transport-m2-common-limit-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::reciprocal_m2_common_si_limit_matches_fdm_and_fem_reference_profiles -- --exact --nocapture'

verify-fem-steady-transport-m2-3d-common-limit-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-m2-3d CARGO_INCREMENTAL=0 cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::reciprocal_m2_3d_she_ishe_common_limit_matches_fdm_and_fem_profiles -- --exact --nocapture'

verify-fdm-m2-heterogeneous-interface-contract:
    docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'cd /workspace && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-m2-interface CARGO_INCREMENTAL=0 cargo test -p fullmag-engine --lib m2_anisotropic_nf_interface_meets_the_declared_physical_balance_tolerance -- --nocapture && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fdm-m2-interface CARGO_INCREMENTAL=0 cargo test -p fullmag-engine --lib m2_mixing_interface_closes_nonzero_absorption_and_sml_with_torque_target -- --nocapture'

verify-fem-steady-transport-critical-remediation:
    POSTGRES_PASSWORD=contract-only MINIO_ROOT_USER=contract-only MINIO_ROOT_PASSWORD=contract-only docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fullmag_fem && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu dispatch::tests::normalized_runtime_markers_reject_short_and_long_marker_vectors -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-runner --features fem-gpu native_fem::steady_transport::tests::preflight_rejects_short_and_long_element_marker_vectors_before_ffi -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-plan spin_transport::tests::fem_boundary_marker_lowering_requires_face_exact_assignment_ownership -- --exact && CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-api router_v2::tests::v2_field_data_plane_reads_canonical_transport_field_artifacts -- --exact && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} FULLMAG_FEM_LIB_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem CARGO_TARGET_DIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets/fem-steady-transport cargo test -p fullmag-api --features fem-gpu router_v2::tests::public_fem_m1_run_is_decoded_by_v2_with_artifact_revisions -- --exact'

# FEM-TD-OBS-003 focused Oersted observable contract.
verify-fem-oersted-observable-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_oersted_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_oersted_contract'

# FEM-TD-PHY-MAT-001: qualified CPU DG0-Ms owner boundary and GPU fail-closed contract.
verify-fem-material-element-ms-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_material_fields_contract fem_element_dg0_workflow_contract fem_mfem_context_contract fem_element_quadrature_material_contract fem_exchange_contract fem_zeeman_contract fem_zeeman_element_quadrature_contract fem_material_runtime_zeeman_contract fem_uniaxial_element_quadrature_contract fem_material_runtime_uniaxial_contract fem_cubic_element_quadrature_contract fem_material_runtime_cubic_contract fem_demag_poisson_contract fem_step_metrics_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_material_fields_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_element_dg0_workflow_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mfem_context_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_element_quadrature_material_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_exchange_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_zeeman_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_zeeman_element_quadrature_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_material_runtime_zeeman_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_uniaxial_element_quadrature_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_material_runtime_uniaxial_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cubic_element_quadrature_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_material_runtime_cubic_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_demag_poisson_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_step_metrics_contract'

# Focused hot-path regression for the allocation-free DG0 step-statistics reduction.
verify-fem-dg0-step-metrics-contract:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_step_metrics_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_step_metrics_contract'

# FEM-TD-PHY-STT-001: source/algebra contract -> managed rebuild -> freshness -> named CPU/GPU fixture.
verify-fem-zhang-li-skew-tetra-runtime:
    just verify-fem-time-domain-native-contract
    just rebuild-fem-runtime
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/cpu.XXXXXX)"; set -o pipefail; just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/gpu.XXXXXX)"; set -o pipefail; just fem-managed-headless gpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/gpu.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/cpu_reversed.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_CURRENT_SIGN=-1 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu_reversed.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/cpu_zero_current.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_CURRENT_SIGN=0 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu_zero_current.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/dt_0.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_STEPS=32 FULLMAG_ZHANG_LI_DT_S=8.881784197001252e-16 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_0.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/dt_1.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_STEPS=64 FULLMAG_ZHANG_LI_DT_S=4.440892098500626e-16 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_1.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/dt_2.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_STEPS=128 FULLMAG_ZHANG_LI_DT_S=2.220446049250313e-16 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_2.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/mesh_0.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_REFINEMENT=0 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_0.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/mesh_1.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_REFINEMENT=1 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_1.log
    output_dir="$(mktemp -d .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/runs/mesh_2.XXXXXX)"; set -o pipefail; FULLMAG_ZHANG_LI_REFINEMENT=2 just fem-managed-headless cpu examples/fem_zhang_li_skew_tetra_runtime.py "$output_dir" \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_2.log
    python3 scripts/validate_fem_zhang_li_skew_tetra_runtime.py \
      --cpu .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu.log \
      --gpu .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/gpu.log \
      --cpu-reversed .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu_reversed.log \
      --cpu-zero-current .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/cpu_zero_current.log \
      --manifest .fullmag/runtimes/fem-gpu-host/manifest.json \
      --acceptance-manifest docs/validation/fem-zhang-li-skew-tetra-runtime-v1.json \
      --study docs/validation/fem-zhang-li-skew-tetra-convergence-study-v1.json \
      --dt-log .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_0.log \
      --dt-log .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_1.log \
      --dt-log .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/dt_2.log \
      --mesh-run examples/assets/zhang_li_skew_tetra_r0.mesh.json=.fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_0.log \
      --mesh-run examples/assets/zhang_li_skew_tetra_r1.mesh.json=.fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_1.log \
      --mesh-run examples/assets/zhang_li_skew_tetra_r2.mesh.json=.fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/mesh_2.log \
      --output .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_zhang_li_skew_tet_affine_v1/summary.json

# FEM-TD-PHY-THERM-001/002: source/algebra contract -> managed CPU runtime.
verify-fem-thermal-cpu-runtime:
    just verify-fem-time-domain-native-contract
    just rebuild-fem-runtime
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_thermal_cpu_v1
    set -o pipefail; FULLMAG_FEM_THERMAL_STEPS=8 FULLMAG_FEM_THERMAL_SEED=17 just fem-managed-headless cpu examples/fem_thermal_cpu_runtime.py \
      | tee .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_thermal_cpu_v1/cpu.log
    python3 scripts/validate_fem_thermal_cpu_runtime.py \
      --log .fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_thermal_cpu_v1/cpu.log \
      --steps 9 --seed 17

# FEM-TD-NUM-RK-001: fixed-final-time, time-dependent Oersted convergence for
# every supported explicit tableau on both strict native FEM lanes.
verify-fem-oersted-rk-time-convergence:
    just verify-fem-time-domain-native-contract
    just rebuild-fem-runtime
    just ensure-managed-fem-runtime
    set -euo pipefail; \
      root=.fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_oersted_rk_time_convergence_v1; \
      rm -rf "$root"; mkdir -p "$root"; \
      for device in cpu gpu; do \
        for integrator in heun rk4 rk23 rk45; do \
          for level in 0 1 2; do \
            case "$level" in \
              0) steps=8; dt=2.842170943040401e-14 ;; \
              1) steps=16; dt=1.4210854715202004e-14 ;; \
              2) steps=32; dt=7.105427357601002e-15 ;; \
            esac; \
            run_dir="$root/${device}_${integrator}_dt${level}"; mkdir -p "$run_dir"; \
            set -o pipefail; FULLMAG_OERSTED_RK_INTEGRATOR="$integrator" FULLMAG_OERSTED_RK_STEPS="$steps" FULLMAG_OERSTED_RK_DT_S="$dt" just fem-managed-headless "$device" examples/fem_oersted_rk_time_convergence.py "$run_dir" \
              | tee "$root/${device}_${integrator}_dt${level}.log"; \
          done; \
        done; \
      done; \
      for device in cpu gpu; do \
        peer=gpu; [ "$device" = gpu ] && peer=cpu; \
        for integrator in heun rk4 rk23 rk45; do \
          python3 scripts/validate_fem_oersted_rk_time_convergence.py \
            --device "$device" --integrator "$integrator" \
            --log "$root/${device}_${integrator}_dt0.log" \
            --log "$root/${device}_${integrator}_dt1.log" \
            --log "$root/${device}_${integrator}_dt2.log" \
            --peer-log "$root/${peer}_${integrator}_dt0.log" \
            --peer-log "$root/${peer}_${integrator}_dt1.log" \
            --peer-log "$root/${peer}_${integrator}_dt2.log" \
            --steps 8 --steps 16 --steps 32; \
        done; \
      done

# FEM-TD-OBS-003: accepted-time public H_oe CPU/GPU artifact fixture.
verify-fem-oersted-observable-runtime:
    set -euo pipefail; \
      root=.fullmag/audits/2026-07-09-backend-llg/remediation/artifacts/fem_td_obs_003_oersted_observable_v1; \
      mkdir -p "$root"; \
      for device in cpu gpu; do \
        run_root="$(mktemp -d "$root/.${device}.run.XXXXXX")"; \
        trap 'rm -rf -- "$run_root"' EXIT; \
        set -o pipefail; FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_OERSTED_OBSERVABLE_PURE=1 FULLMAG_OERSTED_RK_INTEGRATOR=heun FULLMAG_OERSTED_RK_STEPS=8 FULLMAG_OERSTED_RK_DT_S=2.842170943040401e-14 FULLMAG_OERSTED_CURRENT_A=8e-3 just fem-managed-headless "$device" examples/fem_oersted_rk_time_convergence.py | tee "$run_root/driven.log"; \
        set -o pipefail; FULLMAG_ARTIFACT_FIELD_STORAGE=json FULLMAG_OERSTED_OBSERVABLE_PURE=1 FULLMAG_OERSTED_RK_INTEGRATOR=heun FULLMAG_OERSTED_RK_STEPS=8 FULLMAG_OERSTED_RK_DT_S=2.842170943040401e-14 FULLMAG_OERSTED_CURRENT_A=0 just fem-managed-headless "$device" examples/fem_oersted_rk_time_convergence.py | tee "$run_root/zero.log"; \
        mv "$run_root/driven.log" "$root/${device}_driven.log"; \
        mv "$run_root/zero.log" "$root/${device}_zero.log"; \
        trap - EXIT; rmdir "$run_root"; \
      done; \
      python3 scripts/validate_fem_oersted_observable_artifacts.py \
        --cpu-driven "$root/cpu_driven.log" --cpu-zero "$root/cpu_zero.log" \
        --gpu-driven "$root/gpu_driven.log" --gpu-zero "$root/gpu_zero.log" \
        --output "$root/summary.json"; \
      sha256sum "$root"/*.log "$root/summary.json" | tee "$root/SHA256SUMS.txt"

verify-fem-exchange-runtime:
    just ensure-managed-fem-runtime
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    test -f "$runtime_root/manifest.json"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" tests/fem_exchange_validation/results 2>/dev/null || true'\'' EXIT && \
        scripts/verify_fem_exchange_runtime.sh'

verify-fem-frequency-domain-checked-extents:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_frequency_domain_checked_extent_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_frequency_domain_checked_extent_contract'

verify-fem-frequency-domain-mode-kinematics:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_mode_kinematics_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_mode_kinematics_contract'

verify-fem-frequency-domain-dynamic-pencil:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_linearized_dynamic_pencil_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_linearized_dynamic_pencil_contract'

verify-fem-frequency-domain-real-frequency-rotated:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_real_frequency_rotated_pencil_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_real_frequency_rotated_pencil_contract'

verify-fem-frequency-domain-floquet-bloch-scalar:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_floquet_bloch_scalar_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_floquet_bloch_scalar_contract'

# Managed source contracts for the nonzero-k modal foundation.  These targets
# validate the phase-reduced magnetic operator and the bounded demag-k bridges;
# they do not claim a production mesh assembly or physics qualification.
verify-fem-modal-floquet-magnetic-contract:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_floquet_magnetic_operator_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_floquet_magnetic_operator_contract'

# CPU contracts use the dependency-complete image as a toolchain.  CUDA linkage
# is needed by that MFEM build; the Fullmag GPU realization is disabled.  Keep
# this configuration separate from the managed production native build.
verify-fem-modal-floquet-airbox-cpu:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_FEM_REQUIRE_GPU=0 -e FULLMAG_FEM_REQUIRE_CEED=0 -e FULLMAG_MANAGED_FEM_DEVICE=cpu \
      fem-gpu bash -euo pipefail -c 'cd /workspace; build="${FULLMAG_BUILD_ROOT:?managed build root required}/native/floquet-cpu-contracts"; cmake -S native -B "$build" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON; cmake --build "$build" --target fem_floquet_magnetic_operator_contract fem_floquet_bloch_scalar_contract fem_floquet_airbox_operator_contract fem_floquet_dynamic_demag_k_contract fem_floquet_waveguide_demag_k_contract fem_floquet_waveguide_cross_section_contract fem_floquet_modal_solver_contract; export LD_LIBRARY_PATH="$build/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-}"; ctest --test-dir "$build/backends/fem" --output-on-failure --no-tests=error -R "^fem_floquet_(magnetic_operator|bloch_scalar|airbox_operator|dynamic_demag_k|waveguide_demag_k|waveguide_cross_section|modal_solver)_contract$"'

verify-fem-frequency-domain-native-contract:
    powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "{{repo_root}}/scripts/windows/verify_fem_frequency_domain_native_contract.ps1" -Device gpu

verify-fem-frequency-domain-eigen-k0-poisson-airbox-dense-oracle:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_poisson_airbox_eigen_oracle_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_poisson_airbox_eigen_oracle_contract'

verify-fem-frequency-domain-eigen-k0-poisson-airbox-cpu-slepc:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_poisson_airbox_modal_eigen_slepc_contract && FULLMAG_SKIP_GPU_TESTS=1 LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_poisson_airbox_modal_eigen_slepc_contract'

verify-fem-frequency-domain-gpu-petsc-slepc-runtime:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_gpu_petsc_slepc_runtime_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_petsc_slepc_runtime_contract'

verify-fem-frequency-domain-eigen-k0-gpu-petsc-slepc:
    FULLMAG_FEM_RUNTIME_VARIANT=hypre-baseline just ensure-managed-fem-runtime
    FULLMAG_FEM_RUNTIME_VARIANT=hypre-baseline docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_gpu_k0_modal_petsc_slepc_contract && export LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} && FULLMAG_N3_W1_FOCUSED=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract && FULLMAG_N3_W2_FOCUSED=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract && FULLMAG_GPU_TEARDOWN_LIFECYCLE_FOCUSED=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract && FULLMAG_GPU_KSP_DESTROY_ABI_FOCUSED=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract'

# D2 adapter-scale probe only. It routes a sparse algebraic block fixture through
# the scalable production solver controls and exceeds 1024 physical block DOFs.
# It does not replace a real MFEM shared-domain mesh, profiler proof, or R9/Q2.
verify-fem-frequency-domain-eigen-k0-gpu-adapter-scale-contract:
    FULLMAG_FEM_RUNTIME_VARIANT=hypre-baseline just ensure-managed-fem-runtime
    FULLMAG_FEM_RUNTIME_VARIANT=hypre-baseline docker compose --profile fem-gpu run --rm --no-deps \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_gpu_k0_modal_petsc_slepc_contract && export LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-} && FULLMAG_GPU_PRODUCTION_SCALE_FOCUSED=1 ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_gpu_k0_modal_petsc_slepc_contract'

verify-fem-frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action
    docker compose --profile fem-gpu run --rm \
      -e FULLMAG_PA_G3F_OUTPUT_DIR=.fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action 2>/dev/null || true'\'' EXIT && \
        cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && \
        cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_poisson_airbox_modal_eigen_slepc_contract && \
        LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} \
        ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_poisson_airbox_modal_eigen_slepc_contract && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/poisson_airbox_modal_shift_invert_action.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/gpu_modal_shift_invert_action.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/gpu_modal_poisson_airbox_eigensolver.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/gpu_modal_poisson_airbox_descriptor_apply.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/gpu_modal_shift_invert_action_parity.v1.json && \
        python3 scripts/verify_fem_gpu_modal_poisson_airbox_descriptor_apply_artifact.py \
          .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/gpu_modal_poisson_airbox_descriptor_apply.v1.json && \
        python3 scripts/verify_fem_gpu_modal_poisson_airbox_eigensolver_artifact.py \
          .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/eigen/diagnostics/gpu_modal_poisson_airbox_eigensolver.v1.json && \
        python3 scripts/verify_fem_gpu_modal_shift_invert_action_parity_artifact.py \
          .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-gpu-shift-invert-action/gpu_modal_shift_invert_action_parity.v1.json'

verify-fem-frequency-domain-eigen-k0-poisson-airbox-schur-matshell:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_poisson_airbox_schur_matshell_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_poisson_airbox_schur_matshell_contract'

verify-fem-frequency-domain-contract:
    just verify-fem-frequency-domain-native-contract

verify-fem-frequency-domain-gpu:
    just verify-fem-frequency-domain-native-contract

verify-fem-demag-poisson-contract:
    just ensure-managed-fem-runtime
    just verify-fem-demag-poisson-contract-focused

verify-fem-demag-poisson-contract-focused:
    docker compose --profile fem-gpu run --rm \
      fem-gpu bash -lc 'cd /workspace && cmake -S native -B ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native --target fem_demag_poisson_contract fem_demag_delta_potential_contract fem_demag_fem_bem_contract fem_cuda_demag_timing_contract fem_cuda_periodic_demag_contract fem_cuda_periodic_exchange_contract && LD_LIBRARY_PATH=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem:${LD_LIBRARY_PATH:-} ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_demag_poisson_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_demag_delta_potential_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_demag_fem_bem_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_demag_timing_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_periodic_demag_contract && ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/backends/fem/fem_cuda_periodic_exchange_contract'

verify-fem-demag-fem-bem-contract-focused:
    docker compose --profile fem-gpu run --rm --no-deps \
      -e CMAKE_BUILD_PARALLEL_LEVEL="${FULLMAG_NATIVE_BUILD_JOBS:-2}" \
      fem-gpu bash -lc 'cd /workspace && build_dir=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/native/fem-bem-contract && cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF && cmake --build "$build_dir" --target fem_demag_fem_bem_contract fem_demag_fem_bem_gpu_contract && LD_LIBRARY_PATH="$build_dir/backends/fem:${LD_LIBRARY_PATH:-}" "$build_dir/backends/fem/fem_demag_fem_bem_contract" && "$build_dir/backends/fem/fem_demag_fem_bem_gpu_contract"'

verify-fem-fk-sinc-layer-validator:
    python3 -m unittest scripts.test_validate_fem_fk_sinc_layer_runtime -v

verify-fem-frequency-domain-runtime-suite:
    just verify-fem-frequency-domain-runtime
    just verify-fem-frequency-domain-gpu-free-runtime
    just verify-fem-frequency-domain-gpu-free-demag-runtime
    just verify-fem-frequency-domain-free-demag-parity-runtime
    just verify-fem-frequency-domain-gpu-static-periodic-parity-runtime
    just verify-fem-frequency-domain-shared-domain-static-periodic-parity-runtime
    just verify-fem-frequency-domain-cpu-floquet-runtime
    just verify-fem-frequency-domain-gpu-floquet-runtime
    just verify-fem-frequency-domain-cpu-periodic-airbox-demag-smoke-runtime
    just verify-fem-frequency-domain-periodic-airbox-gpu-runtime
    just verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-cpu
    just verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-gpu
    just verify-fem-frequency-domain-gpu-floquet-airbox-unsupported-runtime
    just verify-fem-frequency-domain-gpu-floquet-reciprocal-runtime
    just verify-fem-frequency-domain-eigen-runtime
    just verify-fem-frequency-domain-eigen-dispersion-runtime
    just verify-fem-frequency-domain-eigen-dispersion-window-runtime
    just verify-fem-frequency-domain-eigen-dispersion-de-bv-low-k-runtime
    just verify-fem-fmr-free-demag-airbox-runtime

verify-fem-frequency-response-runtime:
    just verify-fem-frequency-domain-runtime

verify-fem-frequency-domain-eigen-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-runtime
    docker compose --profile fem-gpu run --rm \
      -v "$(readlink -f .fullmag/runtimes/fem-gpu-host):/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/eigen/modes/sample_0000/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py .fullmag/reports/frequency-domain-eigen-runtime/artifacts && \
        rm -rf .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes_frequency_window.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/eigen/modes/sample_0000/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-production-shift-invert-window .fullmag/reports/frequency-domain-eigen-runtime/window-artifacts'

verify-fem-frequency-domain-eigen-dispersion-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-dispersion-runtime
    docker compose --profile fem-gpu run --rm \
      -v "$(readlink -f .fullmag/runtimes/fem-gpu-host):/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-dispersion-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes_dispersion_k_path.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/dispersion/path.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/modes/sample_0003/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/eigen/mode_fields.zarr/sample_0003/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-reference-full-2x2-floquet --require-exchange-only-analytic-dispersion --require-exchange-only-reciprocal-dispersion .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts'
    python3 scripts/plot_fem_frequency_domain_eigen_artifacts.py \
      .fullmag/reports/frequency-domain-eigen-dispersion-runtime/artifacts \
      --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-runtime/plots \
      --modes 0 \
      --dispersion-png examples/dyspersje.png
    test -f .fullmag/reports/frequency-domain-eigen-dispersion-runtime/plots/spectrum.svg
    test -f examples/dyspersje.png

verify-fem-frequency-domain-eigen-dispersion-window-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime
    docker compose --profile fem-gpu run --rm \
      -v "$(readlink -f .fullmag/runtimes/fem-gpu-host):/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes_dispersion_window_k_path.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/dispersion/path.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/modes/sample_0003/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/eigen/mode_fields.zarr/sample_0003/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-production-modal-k-path --require-exchange-only-analytic-dispersion --require-exchange-only-reciprocal-dispersion .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts'
    python3 scripts/plot_fem_frequency_domain_eigen_artifacts.py \
      .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/artifacts \
      --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/plots \
      --modes 0 \
      --dispersion-png examples/dyspersje.png
    test -f .fullmag/reports/frequency-domain-eigen-dispersion-window-runtime/plots/spectrum.svg
    test -f examples/dyspersje.png

verify-fem-frequency-domain-eigen-dispersion-de-bv-low-k-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime
    docker compose --profile fem-gpu run --rm \
      -v "$(readlink -f .fullmag/runtimes/fem-gpu-host):/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes_dispersion_de_bv_low_k.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/dispersion/path.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/modes/sample_0005/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/eigen/mode_fields/sample_0005/mode_0000/vector.bin && \
        test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-low-k-de-bv-analytic-dispersion .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts'
    python3 scripts/plot_fem_frequency_domain_eigen_artifacts.py \
      .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/artifacts \
      --output-dir .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/plots \
      --modes 0 \
      --dispersion-png examples/dyspersje.png
    test -f .fullmag/reports/frequency-domain-eigen-dispersion-de-bv-low-k-runtime/plots/spectrum.svg
    test -f examples/dyspersje.png

verify-fem-frequency-domain-eigen-production-gamma-k-path-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigenmodes_production_gamma_k_path.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/dispersion/path.json && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/modes/sample_0002/mode_0000.json && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/eigen/mode_fields.zarr/sample_0002/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-production-gamma-k-path .fullmag/reports/frequency-domain-eigen-production-gamma-k-path-runtime/artifacts'

verify-fem-frequency-domain-eigen-k0-kittel-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_kittel_zeeman_no_demag.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/validation/kittel_k0_pbc/summary.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts/validation/kittel_k0_pbc/points.v1.csv && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-k0-kittel-field-sweep .fullmag/reports/frequency-domain-eigen-k0-kittel-runtime/artifacts'

verify-fem-frequency-domain-eigen-k0-kittel-demag-cpu:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-demag
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-demag
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-demag 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_kittel_thinfilm_demag.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/validation/kittel_k0_pbc/summary.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts/validation/kittel_k0_pbc/points.v1.csv && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-k0-kittel-demag .fullmag/reports/frequency-domain-eigen-k0-kittel-demag/artifacts'

verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-cpu:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_kittel_periodic_airbox.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/validation/kittel_k0_pbc/summary.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/validation/kittel_k0_pbc/points.v1.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts/validation/kittel_k0_pbc/convergence.v1.csv && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-k0-kittel-periodic-airbox-demag .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox/artifacts'

verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-cpu:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence 2>/dev/null || true'\'' EXIT && \
        report=.fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence && \
        rm -rf "$report/mesh" "$report/airbox" "$report/aggregate" && \
        run_case() { \
          label="$1"; mag_hmax="$2"; mag_hmin="$3"; airbox_hmax="$4"; airbox_factor="$5"; \
          root="$report/$label/artifacts"; \
          FULLMAG_K0_KITTEL_MAG_HMAX_NM="$mag_hmax" \
          FULLMAG_K0_KITTEL_MAG_HMIN_NM="$mag_hmin" \
          FULLMAG_K0_KITTEL_AIRBOX_HMAX_NM="$airbox_hmax" \
          FULLMAG_K0_KITTEL_AIRBOX_FACTOR="$airbox_factor" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            examples/fem_eigen_k0_kittel_periodic_airbox.py \
            --backend fem --headless --json --output-dir "$root" && \
          python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
            --require-k0-kittel-periodic-airbox-demag "$root"; \
        } && \
        run_case mesh/coarse 24 12 40 9 && \
        run_case mesh/medium 20 10 40 9 && \
        run_case mesh/fine 16 8 40 9 && \
        run_case airbox/small 16 8 40 5 && \
        run_case airbox/medium 16 8 40 7 && \
        run_case airbox/large 16 8 40 9 && \
        python3 scripts/verify_fem_eigen_k0_periodic_airbox_convergence.py \
          --mesh-root "$report/mesh/coarse/artifacts" \
          --mesh-root "$report/mesh/medium/artifacts" \
          --mesh-root "$report/mesh/fine/artifacts" \
          --airbox-root "$report/airbox/small/artifacts" \
          --airbox-root "$report/airbox/medium/artifacts" \
          --airbox-root "$report/airbox/large/artifacts" \
          --output-dir "$report/aggregate"'

verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu 2>/dev/null || true'\'' EXIT && \
        report=.fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu && \
        rm -rf "$report/mesh" "$report/airbox" "$report/aggregate" && \
        run_case() { \
          label="$1"; mag_hmax="$2"; mag_hmin="$3"; airbox_hmax="$4"; airbox_factor="$5"; \
          root="$report/$label/artifacts"; \
          FULLMAG_K0_KITTEL_MAG_HMAX_NM="$mag_hmax" \
          FULLMAG_K0_KITTEL_MAG_HMIN_NM="$mag_hmin" \
          FULLMAG_K0_KITTEL_AIRBOX_HMAX_NM="$airbox_hmax" \
          FULLMAG_K0_KITTEL_AIRBOX_FACTOR="$airbox_factor" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            examples/fem_eigen_k0_kittel_periodic_airbox_gpu.py \
            --backend fem --headless --json --output-dir "$root" && \
          python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
            --require-gpu-modal-k0-periodic-airbox-provenance "$root"; \
        } && \
        run_case mesh/coarse 24 12 40 9 && \
        run_case mesh/medium 20 10 40 9 && \
        run_case mesh/fine 16 8 40 9 && \
        run_case airbox/small 16 8 40 5 && \
        run_case airbox/medium 16 8 40 7 && \
        run_case airbox/large 16 8 40 9 && \
        python3 scripts/verify_fem_eigen_k0_periodic_airbox_convergence.py \
          --mesh-root "$report/mesh/coarse/artifacts" \
          --mesh-root "$report/mesh/medium/artifacts" \
          --mesh-root "$report/mesh/fine/artifacts" \
          --airbox-root "$report/airbox/small/artifacts" \
          --airbox-root "$report/airbox/medium/artifacts" \
          --airbox-root "$report/airbox/large/artifacts" \
          --execution-lane production_gpu \
          --output-dir "$report/aggregate"'

verify-fem-frequency-domain-eigen-k0-kittel-gpu-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_kittel_zeeman_no_demag_gpu.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/validation/kittel_k0_pbc/summary.v1.json && \
        test -f .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts/validation/kittel_k0_pbc/points.v1.csv && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py --require-k0-kittel-field-sweep --require-gpu-modal-k0-kittel-provenance .fullmag/reports/frequency-domain-eigen-k0-kittel-gpu-runtime/artifacts'

verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-gpu:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_kittel_periodic_airbox_gpu.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu/artifacts && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
          --require-gpu-modal-k0-periodic-airbox-provenance \
          .fullmag/reports/frequency-domain-eigen-k0-kittel-periodic-airbox-gpu/artifacts'

verify-fem-periodic-antidot-relax-eigenmodes-runtime device="cpu":
    just ensure-managed-fem-runtime
    mode="{{device}}"; \
    case "$mode" in cpu|gpu) ;; \
      *) echo "device must be cpu or gpu" >&2; exit 2 ;; \
    esac; \
    if [ "$mode" = cpu ]; then \
      profile=fem-modal-cpu; service=fem-modal-cpu; verifier_flag=--require-k0-periodic-airbox-production; \
    else \
      profile=fem-gpu; service=fem-gpu; verifier_flag=--require-gpu-modal-k0-periodic-airbox-production; \
    fi; \
    root="${FULLMAG_ANTIDOT_E2E_REPORT_ROOT:-.fullmag/reports/fem-periodic-antidot-relax-eigenmodes/$mode}"; \
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile "$profile" run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_PERIODIC_ANTIDOT_RELAX_TOL_T="${FULLMAG_PERIODIC_ANTIDOT_RELAX_TOL_T:-1e-6}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_DEVICE="$mode" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET:-frequency_window}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET_GHZ="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET_GHZ:-2.0}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_MODE_COUNT="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_MODE_COUNT:-8}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_SAVE_MODE_COUNT="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_SAVE_MODE_COUNT:-4}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EQUILIBRIUM_CACHE="${FULLMAG_PERIODIC_ANTIDOT_EQUILIBRIUM_CACHE:-}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_DOMAIN_MESH="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_DOMAIN_MESH:-}" \
      -e FULLMAG_PERIODIC_ANTIDOT_EIGEN_EQUILIBRIUM_STATE="${FULLMAG_PERIODIC_ANTIDOT_EIGEN_EQUILIBRIUM_STATE:-}" \
      -e FULLMAG_ANTIDOT_E2E_REPORT_ROOT="$root" \
      -e FULLMAG_ANTIDOT_E2E_VERIFIER_FLAG="$verifier_flag" \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      "$service" bash -lc 'set -euo pipefail; cd /workspace; \
        root="$FULLMAG_ANTIDOT_E2E_REPORT_ROOT"; \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" "$root" 2>/dev/null || true'\'' EXIT; \
        rm -rf "$root"; \
        mkdir -p "$root"; \
        TIMEFORMAT='\''real_seconds=%R user_seconds=%U system_seconds=%S'\''; \
        { time .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            examples/fem_periodic_antidot_relax_eigenmodes.py \
            --backend fem \
            --mode strict \
            --precision double \
            --headless \
            --json \
            --workspace-root "$root/workspace-history" \
            --output-dir "$root/artifacts" \
          2>&1 | tee "$root/runtime.log"; } 2> "$root/time.txt"; \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
          "$FULLMAG_ANTIDOT_E2E_VERIFIER_FLAG" \
          "$root/artifacts"; \
        python3 scripts/validate_fem_periodic_antidot_relax_eigenmodes_runtime.py \
          "$root" \
          --device "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_DEVICE" \
          --expected-target "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET" \
          --expected-mode-count "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_MODE_COUNT" \
          --expected-saved-mode-count "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_SAVE_MODE_COUNT" \
          $(if [ "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET" = nearest ]; then \
              printf -- "--expected-target-frequency-ghz %s" \
                "$FULLMAG_PERIODIC_ANTIDOT_EIGEN_TARGET_GHZ"; \
            fi)'

verify-fem-frequency-domain-eigen-k0-poisson-airbox-production-cpu:
    test -n "${FULLMAG_FEM_K0_CPU_SCOPE_JSON:-}" || { echo "production CPU gate is blocked: FULLMAG_FEM_K0_CPU_SCOPE_JSON is required" >&2; exit 1; }
    test -n "${FULLMAG_FEM_K0_CPU_EVIDENCE_MANIFEST:-}" || { echo "production CPU gate is blocked: FULLMAG_FEM_K0_CPU_EVIDENCE_MANIFEST is required" >&2; exit 1; }
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-modal-cpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_K0_PRODUCTION_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-modal-cpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_poisson_airbox_production.py \
          --backend fem --headless --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
          --require-k0-periodic-airbox-production \
          .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts'
    just write-fem-frequency-domain-validation-bundle .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts "$FULLMAG_FEM_K0_CPU_SCOPE_JSON" cpu "$FULLMAG_FEM_K0_CPU_EVIDENCE_MANIFEST"
    record=".fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts/validation/frequency_domain_production_dod.v1.json"; \
    test -f "$record" || { echo "production CPU gate is blocked: missing frequency_domain_production_dod.v1 record" >&2; exit 1; }; \
    python3 scripts/verify_fem_frequency_domain_production_dod.py \
      --record "$record" \
      --bundle-root .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts; \
    test "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["promotion_decision"])' "$record")" = "production_qualified" || { echo "production CPU gate is blocked: promotion_decision is not production_qualified" >&2; exit 1; }; \
    test "$(python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1]))["open_blockers"]))' "$record")" = "[]" || { echo "production CPU gate is blocked: open_blockers is not empty" >&2; exit 1; }

verify-fem-frequency-domain-eigen-k0-poisson-airbox-production-gpu:
    test -n "${FULLMAG_FEM_K0_GPU_SCOPE_JSON:-}" || { echo "production GPU gate is blocked: FULLMAG_FEM_K0_GPU_SCOPE_JSON is required" >&2; exit 1; }
    test -n "${FULLMAG_FEM_K0_GPU_EVIDENCE_MANIFEST:-}" || { echo "production GPU gate is blocked: FULLMAG_FEM_K0_GPU_EVIDENCE_MANIFEST is required" >&2; exit 1; }
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu
    mkdir -p .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_K0_PRODUCTION_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_eigen_k0_poisson_airbox_production.py \
          --backend fem --headless --json \
          --output-dir .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py \
          --require-gpu-modal-k0-periodic-airbox-production \
          .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts'
    just write-fem-frequency-domain-validation-bundle .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts "$FULLMAG_FEM_K0_GPU_SCOPE_JSON" gpu "$FULLMAG_FEM_K0_GPU_EVIDENCE_MANIFEST"
    record=".fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts/validation/frequency_domain_production_dod.v1.json"; \
    test -f "$record" || { echo "production GPU gate is blocked: missing frequency_domain_production_dod.v1 record" >&2; exit 1; }; \
    python3 scripts/verify_fem_frequency_domain_production_dod.py \
      --record "$record" \
      --bundle-root .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts; \
    test "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["promotion_decision"])' "$record")" = "production_qualified" || { echo "production GPU gate is blocked: promotion_decision is not production_qualified" >&2; exit 1; }; \
    test "$(python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[1]))["open_blockers"]))' "$record")" = "[]" || { echo "production GPU gate is blocked: open_blockers is not empty" >&2; exit 1; }

write-fem-frequency-domain-validation-bundle bundle_root scope_json expected_device evidence_manifest:
    python3 scripts/write_fem_frequency_domain_validation_bundle.py --bundle-root "{{bundle_root}}" --scope "{{scope_json}}" --expected-device "{{expected_device}}" --evidence-manifest "{{evidence_manifest}}"

verify-fem-frequency-domain-eigen-k0-poisson-airbox-production-release:
    just verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-cpu
    just verify-fem-frequency-domain-eigen-k0-kittel-periodic-airbox-convergence-gpu
    just verify-fem-frequency-domain-eigen-k0-poisson-airbox-production-cpu
    just verify-fem-frequency-domain-eigen-k0-poisson-airbox-production-gpu
    test -n "${FULLMAG_FEM_K0_PERFORMANCE_JSON:-}" || { echo "production release is blocked: FULLMAG_FEM_K0_PERFORMANCE_JSON is required" >&2; exit 1; }
    just verify-fem-frequency-domain-eigen-k0-poisson-airbox-performance "$FULLMAG_FEM_K0_PERFORMANCE_JSON"
    python3 scripts/verify_fem_eigen_k0_periodic_airbox_cpu_gpu_parity.py \
      --cpu .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-cpu/artifacts \
      --gpu .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-gpu/artifacts \
      --output .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-release/cpu_gpu_parity.v1.json

run-fem-frequency-domain-eigen-k0-poisson-airbox-performance-case *args:
    phase="${FULLMAG_K0_PERFORMANCE_PHASE:-run}"; \
    run_id="${FULLMAG_K0_PERFORMANCE_RUN_ID:-}"; \
    dof_count="${FULLMAG_K0_PERFORMANCE_DOF_COUNT:-}"; \
    case "$phase" in \
      run) \
        test -n "$run_id" || { echo "K0 performance case requires FULLMAG_K0_PERFORMANCE_RUN_ID" >&2; exit 2; }; \
        case "$run_id" in *[!A-Za-z0-9._-]*) echo "unsupported K0 performance run id: $run_id" >&2; exit 2 ;; esac; \
        test -n "$dof_count" || { echo "K0 performance case requires FULLMAG_K0_PERFORMANCE_DOF_COUNT" >&2; exit 2; }; \
        test -n "${FULLMAG_K0_PERFORMANCE_NATIVE_DIAGNOSTICS:-}" || { echo "K0 performance case requires FULLMAG_K0_PERFORMANCE_NATIVE_DIAGNOSTICS" >&2; exit 2; }; \
        case "$dof_count" in \
          128) mag_hmax=20.0; mag_hmin=10.0; airbox_hmax=40.0 ;; \
          256) mag_hmax=10.0; mag_hmin=5.0; airbox_hmax=20.0 ;; \
          512) mag_hmax=5.0; mag_hmin=2.5; airbox_hmax=10.0 ;; \
          *) echo "unsupported K0 performance DOF tier: $dof_count (expected 128, 256, or 512)" >&2; exit 2 ;; \
        esac; \
        repeat=0; case "$run_id" in *reuse) repeat=1 ;; esac; \
        case_root=".fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance/$run_id"; \
        artifacts="$case_root/artifacts"; \
        rm -rf "$case_root"; mkdir -p "$artifacts" "$(dirname "$FULLMAG_K0_PERFORMANCE_NATIVE_DIAGNOSTICS")"; \
        runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; test -x "$runtime_root/bin/fullmag-fem-gpu"; \
        docker compose --profile fem-gpu run --rm \
          -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
          -e PYTHONPATH=/workspace/packages/fullmag-py/src \
          -e FULLMAG_PYTHON=/usr/bin/python3 \
          -e FULLMAG_FDM_EXECUTION=cpu \
          -e FULLMAG_FEM_EXECUTION=gpu \
          -e FULLMAG_RELAX_DEVICE=gpu \
          -e FULLMAG_K0_PRODUCTION_DEVICE=gpu \
          -e FULLMAG_K0_PRODUCTION_MAG_HMAX_NM="$mag_hmax" \
          -e FULLMAG_K0_PRODUCTION_MAG_HMIN_NM="$mag_hmin" \
          -e FULLMAG_K0_PRODUCTION_AIRBOX_HMAX_NM="$airbox_hmax" \
          -e FULLMAG_K0_PERFORMANCE_REPEAT="$repeat" \
          -e FULLMAG_K0_PERFORMANCE_ARTIFACTS="$artifacts" \
          -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
          -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
          -e FULLMAG_HOST_UID="$(id -u)" \
          -e FULLMAG_HOST_GID="$(id -g)" \
          fem-gpu bash -lc 'cd /workspace && \
            trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance 2>/dev/null || true'\'' EXIT && \
            rm -rf "$FULLMAG_K0_PERFORMANCE_ARTIFACTS" && mkdir -p "$FULLMAG_K0_PERFORMANCE_ARTIFACTS" && \
            .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
              examples/fem_eigen_k0_poisson_airbox_production.py \
              --backend fem --headless --json --output-dir "$FULLMAG_K0_PERFORMANCE_ARTIFACTS"'; \
        test -f "$artifacts/eigen/diagnostics/solver.v1.json" || { echo "K0 performance case did not produce native diagnostics" >&2; exit 1; }; \
        cp "$artifacts/eigen/diagnostics/solver.v1.json" "$FULLMAG_K0_PERFORMANCE_NATIVE_DIAGNOSTICS"; \
        ;; \
      cancellation) \
        test -n "${FULLMAG_K0_PERFORMANCE_PARTIAL_ARTIFACT:-}" || { echo "K0 cancellation case requires FULLMAG_K0_PERFORMANCE_PARTIAL_ARTIFACT" >&2; exit 2; }; \
        cancel_root=".fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance/cancellation"; \
        cancel_artifacts="$cancel_root/artifacts"; \
        rm -rf "$cancel_root"; mkdir -p "$cancel_artifacts" "$(dirname "$FULLMAG_K0_PERFORMANCE_PARTIAL_ARTIFACT")"; \
        runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; test -x "$runtime_root/bin/fullmag-fem-gpu"; \
        set +e; docker compose --profile fem-gpu run --rm \
          -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
          -e PYTHONPATH=/workspace/packages/fullmag-py/src \
          -e FULLMAG_PYTHON=/usr/bin/python3 \
          -e FULLMAG_FDM_EXECUTION=cpu \
          -e FULLMAG_FEM_EXECUTION=gpu \
          -e FULLMAG_RELAX_DEVICE=gpu \
          -e FULLMAG_K0_PRODUCTION_DEVICE=gpu \
          -e FULLMAG_K0_PERFORMANCE_CANCEL_ARTIFACTS="$cancel_artifacts" \
          -e FULLMAG_FEM_EIGEN_CANCEL_AFTER_MS="${FULLMAG_FEM_EIGEN_CANCEL_AFTER_MS:-25}" \
          -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
          -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
          -e FULLMAG_HOST_UID="$(id -u)" \
          -e FULLMAG_HOST_GID="$(id -g)" \
          fem-gpu bash -lc 'cd /workspace && \
            trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance/cancellation 2>/dev/null || true'\'' EXIT && \
            rm -rf "$FULLMAG_K0_PERFORMANCE_CANCEL_ARTIFACTS" && mkdir -p "$FULLMAG_K0_PERFORMANCE_CANCEL_ARTIFACTS" && \
            .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
              examples/fem_eigen_k0_poisson_airbox_production.py \
              --backend fem --headless --json --output-dir "$FULLMAG_K0_PERFORMANCE_CANCEL_ARTIFACTS"'; \
        status=$?; set -e; \
        test -f "$cancel_artifacts/eigen/partial.v1.json" || { echo "K0 cancellation did not preserve eigen/partial.v1.json (status=$status)" >&2; exit 1; }; \
        cp "$cancel_artifacts/eigen/partial.v1.json" "$FULLMAG_K0_PERFORMANCE_PARTIAL_ARTIFACT"; \
        ;; \
      sanitizer) \
        test -n "${FULLMAG_K0_PERFORMANCE_SANITIZER_LOG:-}" || { echo "K0 sanitizer case requires FULLMAG_K0_PERFORMANCE_SANITIZER_LOG" >&2; exit 2; }; \
        sanitizer_root=".fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance/sanitizer"; \
        sanitizer_artifacts="$sanitizer_root/artifacts"; \
        rm -rf "$sanitizer_root"; mkdir -p "$sanitizer_artifacts" "$(dirname "$FULLMAG_K0_PERFORMANCE_SANITIZER_LOG")"; \
        runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; test -x "$runtime_root/bin/fullmag-fem-gpu"; \
        docker compose --profile fem-gpu run --rm \
          -v "$runtime_root:/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
          -e PYTHONPATH=/workspace/packages/fullmag-py/src \
          -e FULLMAG_PYTHON=/usr/bin/python3 \
          -e FULLMAG_FDM_EXECUTION=cpu \
          -e FULLMAG_FEM_EXECUTION=gpu \
          -e FULLMAG_RELAX_DEVICE=gpu \
          -e FULLMAG_K0_PRODUCTION_DEVICE=gpu \
          -e FULLMAG_K0_PERFORMANCE_SANITIZER_ARTIFACTS="$sanitizer_artifacts" \
          -e FULLMAG_K0_PERFORMANCE_SANITIZER_LOG="${FULLMAG_K0_PERFORMANCE_SANITIZER_LOG}" \
          -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
          -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
          -e FULLMAG_HOST_UID="$(id -u)" \
          -e FULLMAG_HOST_GID="$(id -g)" \
          fem-gpu bash -lc 'cd /workspace && \
            trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-performance/sanitizer 2>/dev/null || true'\'' EXIT && \
            rm -rf "$FULLMAG_K0_PERFORMANCE_SANITIZER_ARTIFACTS" && mkdir -p "$FULLMAG_K0_PERFORMANCE_SANITIZER_ARTIFACTS" && \
            command -v compute-sanitizer >/dev/null 2>&1 || { echo "compute-sanitizer is unavailable in the managed FEM GPU image" >&2; exit 127; }; \
            compute-sanitizer --tool memcheck --error-exitcode 1 --log-file "$FULLMAG_K0_PERFORMANCE_SANITIZER_LOG" \
              .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
              examples/fem_eigen_k0_poisson_airbox_production.py \
              --backend fem --headless --json --output-dir "$FULLMAG_K0_PERFORMANCE_SANITIZER_ARTIFACTS"'; \
        test -f "$FULLMAG_K0_PERFORMANCE_SANITIZER_LOG" || { echo "compute-sanitizer did not write its log" >&2; exit 1; }; \
        ;; \
      *) echo "unsupported FULLMAG_K0_PERFORMANCE_PHASE: $phase" >&2; exit 2 ;; \
    esac

capture-fem-frequency-domain-eigen-k0-poisson-airbox-performance config_json output_json:
    just ensure-python
    just ensure-managed-fem-runtime
    python3 scripts/capture_fem_eigen_k0_periodic_airbox_performance.py --config "{{config_json}}" --output "{{output_json}}"

verify-fem-frequency-domain-eigen-k0-poisson-airbox-performance input_json:
    python3 scripts/verify_fem_eigen_k0_periodic_airbox_performance.py "{{input_json}}" \
      --output .fullmag/reports/frequency-domain-eigen-k0-poisson-airbox-production-release/performance.v1.json

fem-fmr-free-demag-airbox-example:
    just verify-fem-fmr-free-demag-airbox-runtime
    printf '\nFMR free-boundary demag-airbox example outputs:\n'
    printf '  spectrum: .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/spectrum.v2.json\n'
    printf '  mode metadata: .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/modes/sample_0000/mode_0000.json\n'
    printf '  mode field: .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0\n'
    printf '  plots: .fullmag/reports/fmr-free-demag-airbox-runtime/plots\n'

fem-fmr-free-demag-airbox-ui:
    just fullmag-reference fem cpu examples/fem_fmr_free_demag_airbox_smoke.py

fem-fmr-periodic-k0-example:
    just verify-fem-fmr-periodic-k0-runtime
    printf '\nFMR periodic k=0 antidot response outputs:\n'
    printf '  response sweep: .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/magnetic_response_sweep.v2.json\n'
    printf '  frequency point: .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/frequency_points/frequency_0000.json\n'
    printf '  response field: .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0\n'
    printf '  periodic pairs: .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/mesh/periodic_pairs.v1.json\n'
    printf '  manifest: .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/frequency_domain/manifest.v1.json\n'

run-fem-periodic-antidot-frequency-driven-managed-headless fem_execution="script" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/artifacts
    mkdir -p .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in script|SCRIPT|auto|AUTO|0|gpu|GPU) mode="gpu" ;; cpu|CPU) echo "unsupported FEM execution mode for periodic-antidot frequency-driven example: this example exercises the native GPU periodic-airbox dynamic-demag response slice" >&2; exit 2 ;; *) echo "unsupported FEM execution mode: $mode (expected gpu)" >&2; exit 2 ;; esac; \
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FMR_DEVICE=gpu \
      -e FULLMAG_PERIODIC_ANTIDOT_FREQUENCY_STAGE=relax \
      -e FULLMAG_FEM_GPU_DEMAG_MODE="${FULLMAG_FEM_GPU_DEMAG_MODE:-device_hypre_poisson}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" \
      -e FULLMAG_CPU_THREADS="{{cpu_threads}}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-1000}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relax_artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          --dev examples/fem_periodic_antidot_relax_exchange_coupled_frequency_driven.py \
          --headless \
          --json \
          --output-dir .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relax_artifacts'
    test -f .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relax_artifacts/m_final.json
    python3 scripts/write_fem_magnetic_initial_state_from_shared_domain.py .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relax_artifacts .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relaxed_magnetic_initial_state.json
    test -f .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relaxed_magnetic_initial_state.json
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FMR_DEVICE=gpu \
      -e FULLMAG_PERIODIC_ANTIDOT_FREQUENCY_STAGE=response \
      -e FULLMAG_PERIODIC_ANTIDOT_RELAXED_MAGNETIC_STATE=/workspace/.fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/relaxed_magnetic_initial_state.json \
      -e FULLMAG_FEM_GPU_DEMAG_MODE="${FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE:-hybrid_cpu_poisson}" \
      -e FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE="${FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE:-hybrid_cpu_poisson}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" \
      -e FULLMAG_CPU_THREADS="{{cpu_threads}}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-1000}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD:-1.0}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS:-16}" \
      -e FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS="${FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS:-4}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          --dev examples/fem_periodic_antidot_relax_exchange_coupled_frequency_driven.py \
          --headless \
          --json \
          --output-dir .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/artifacts'
    FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE="${FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE:-hybrid_cpu_poisson}" FULLMAG_FEM_FREQUENCY_RESPONSE_DELTA_PHI_FLUX_MAX_TOLERANCE_T="${FULLMAG_FEM_FREQUENCY_RESPONSE_DELTA_PHI_FLUX_MAX_TOLERANCE_T:-2e-2}" python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-periodic-airbox-gpu-demag-solved .fullmag/reports/fem-periodic-antidot-frequency-driven-runtime/artifacts

run-permalloy-box-fmr-modes:
    just verify-permalloy-box-fmr-modes-runtime
    printf '\nPermalloy strip-hole modal FMR example outputs:\n'
    printf '  spectrum: .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/spectrum.v2.json\n'
    printf '  mode metadata: .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/modes/sample_0000/mode_0000.json\n'
    printf '  mode field: .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0\n'
    printf '  plots: .fullmag/reports/permalloy-box-fmr-modes/plots\n'

verify-permalloy-box-fmr-modes-runtime:
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/permalloy-box-fmr-modes
    mkdir -p .fullmag/reports/permalloy-box-fmr-modes
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      fem-gpu bash -lc 'cd /workspace && \
        rm -rf .fullmag/reports/permalloy-box-fmr-modes/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/permalloy_box_relax_300x1000x10nm.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/permalloy-box-fmr-modes/artifacts && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/modes/sample_0000/mode_0000.json && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py .fullmag/reports/permalloy-box-fmr-modes/artifacts && \
        python3 scripts/plot_fem_frequency_domain_eigen_artifacts.py \
          .fullmag/reports/permalloy-box-fmr-modes/artifacts \
          --output-dir .fullmag/reports/permalloy-box-fmr-modes/plots \
          --modes 0,1,2,3 && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/spectrum.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_real.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_imag.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_complex.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_abs.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_phase.svg && \
        test -f .fullmag/reports/permalloy-box-fmr-modes/plots/mode_sample_0000_mode_0000_animation.svg'

verify-fem-fmr-free-demag-airbox-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fmr-free-demag-airbox-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fmr-free-demag-airbox-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fmr-free-demag-airbox-runtime
    mkdir -p .fullmag/reports/fmr-free-demag-airbox-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fmr-free-demag-airbox-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_fmr_free_demag_airbox_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/spectrum.v2.json && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/branches.v2.json && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/dispersion.csv && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/modes/sample_0000/mode_0000.json && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_eigen_artifacts.py .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts && \
        python3 scripts/plot_fem_frequency_domain_eigen_artifacts.py \
          .fullmag/reports/fmr-free-demag-airbox-runtime/artifacts \
          --output-dir .fullmag/reports/fmr-free-demag-airbox-runtime/plots \
          --modes 0,1,2 && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/spectrum.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_real.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_imag.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_complex.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_abs.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_phase.svg && \
        test -f .fullmag/reports/fmr-free-demag-airbox-runtime/plots/mode_sample_0000_mode_0000_animation.svg'

verify-fem-fmr-periodic-k0-runtime:
    just verify-fem-frequency-domain-periodic-airbox-runtime

verify-fem-frequency-domain-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-runtime
    mkdir -p .fullmag/reports/frequency-domain-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_cpu_free_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py .fullmag/reports/frequency-domain-runtime/artifacts'

verify-fem-frequency-domain-periodic-airbox-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.75}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts && \
        FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-runtime/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-runtime/mesh && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$FROZEN_SOURCE" && \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-runtime/artifacts'

verify-fem-frequency-domain-periodic-airbox-promotion-artifacts:
    test -n "${FULLMAG_FMR_PROMOTION_ARTIFACTS}" || { echo "FULLMAG_FMR_PROMOTION_ARTIFACTS must point to a M5-gated periodic-airbox response artifact root" >&2; exit 2; }
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py \
      --require-periodic-airbox-cpu-demag-solved \
      --require-frozen-magnetic-submesh \
      --require-m5-equilibrium-provenance \
      --require-min-frequency-points "${FULLMAG_FMR_PROMOTION_MIN_FREQUENCY_POINTS:-5}" \
      --require-response-peak \
      --require-field-payloads-for-frequency-points \
      --require-derived-peak-mode \
      "${FULLMAG_FMR_PROMOTION_ARTIFACTS}"

verify-fem-frequency-domain-periodic-airbox-spectrum-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.5,2.75,3.0}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts && \
        FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/mesh && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$FROZEN_SOURCE" && \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/frequency_points/frequency_0002.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/field_payloads.zarr/frequency_0002/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 3 --require-response-peak --require-field-payloads-for-frequency-points .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts && \
        python3 scripts/derive_fem_frequency_response_modes.py .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 3 --require-response-peak --require-field-payloads-for-frequency-points --require-derived-peak-mode .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts/response/derived_modes/fmr_peak_mode.v1.json'

verify-fem-frequency-domain-periodic-airbox-spectrum-bounded-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.5,2.75,3.0}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-512}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-512}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts && \
        FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/mesh && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$FROZEN_SOURCE" && \
        set +e; \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts; \
        RESPONSE_STATUS=$?; \
        set -e; \
        echo "response_status=$RESPONSE_STATUS" > .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/status.txt && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --allow-solve-error --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-spectrum-bounded-runtime/artifacts'

fem-frequency-response-refinement-env:
    # Prints export FULLMAG_FMR_FREQUENCIES_GHZ=... for the next refined FMR sweep.
    python3 scripts/fem_frequency_response_refinement_env.py --shell-export "${FULLMAG_FMR_REFINEMENT_SOURCE_ARTIFACTS:-.fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts}"

verify-fem-frequency-domain-periodic-airbox-refined-spectrum-runtime:
    just ensure-managed-fem-runtime
    REFINEMENT_SOURCE_ARTIFACTS="${FULLMAG_FMR_REFINEMENT_SOURCE_ARTIFACTS:-.fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts}" && \
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 3 --require-response-peak --require-field-payloads-for-frequency-points --require-derived-peak-mode "$REFINEMENT_SOURCE_ARTIFACTS" && \
    REFINED_FREQUENCIES_GHZ="$(python3 scripts/fem_frequency_response_refinement_env.py "$REFINEMENT_SOURCE_ARTIFACTS")" && \
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime 2>/dev/null || true'; fi && \
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime && \
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime && \
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="$REFINED_FREQUENCIES_GHZ" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts && \
        FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/mesh && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$FROZEN_SOURCE" && \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/frequency_points/frequency_0004.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/field_payloads.zarr/frequency_0004/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 5 --require-response-peak --require-interior-response-peak --require-field-payloads-for-frequency-points .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts && \
        python3 scripts/derive_fem_frequency_response_modes.py .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 5 --require-response-peak --require-interior-response-peak --require-field-payloads-for-frequency-points --require-derived-peak-mode .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-refined-spectrum-runtime/artifacts/response/derived_modes/fmr_peak_mode.v1.json'

verify-fem-frequency-domain-periodic-airbox-z-padding-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_EQUILIBRIUM_SOURCE=provided \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.75}" \
      -e FULLMAG_FMR_AIRBOX_REFERENCE_THICKNESS_NM="${FULLMAG_FMR_AIRBOX_REFERENCE_THICKNESS_NM:-120}" \
      -e FULLMAG_FMR_AIRBOX_CANDIDATE_THICKNESS_NM="${FULLMAG_FMR_AIRBOX_CANDIDATE_THICKNESS_NM:-150}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts && \
        FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/mesh && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$FROZEN_SOURCE" && \
        FULLMAG_FMR_AIRBOX_THICKNESS_NM="$FULLMAG_FMR_AIRBOX_REFERENCE_THICKNESS_NM" \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts && \
        FULLMAG_FMR_AIRBOX_THICKNESS_NM="$FULLMAG_FMR_AIRBOX_CANDIDATE_THICKNESS_NM" \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --compare-airbox-reference .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/reference/artifacts .fullmag/reports/frequency-domain-periodic-airbox-z-padding-runtime/candidate/artifacts'

verify-fem-frequency-domain-periodic-airbox-supercell-artifacts:
    test -n "${FULLMAG_FMR_SUPERCELL_ARTIFACTS}" || { echo "FULLMAG_FMR_SUPERCELL_ARTIFACTS must point to completed supercell artifacts" >&2; exit 2; }
    python3 scripts/verify_fem_frequency_domain_supercell_artifacts.py \
      --unit-cell "${FULLMAG_FMR_UNIT_CELL_ARTIFACTS:-.fullmag/reports/frequency-domain-periodic-airbox-spectrum-runtime/artifacts}" \
      --supercell "${FULLMAG_FMR_SUPERCELL_ARTIFACTS}" \
      --repeat-x "${FULLMAG_FMR_SUPERCELL_REPEAT_X:-2}" \
      --repeat-y "${FULLMAG_FMR_SUPERCELL_REPEAT_Y:-2}" \
      --write-report "${FULLMAG_FMR_SUPERCELL_REPORT:-.fullmag/reports/frequency-domain-periodic-airbox-supercell-validation/supercell_validation.v1.json}"

verify-fem-frequency-domain-periodic-airbox-supercell-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_EQUILIBRIUM_SOURCE=provided \
      -e FULLMAG_FMR_SUPERCELL_REPEAT_X="${FULLMAG_FMR_SUPERCELL_REPEAT_X:-2}" \
      -e FULLMAG_FMR_SUPERCELL_REPEAT_Y="${FULLMAG_FMR_SUPERCELL_REPEAT_Y:-2}" \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.5,2.75,3.0}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime 2>/dev/null || true'\'' EXIT && \
        UNIT_FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/unit/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        SUPERCELL_FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/unit/mesh && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell/mesh && \
        FULLMAG_FMR_SUPERCELL_REPEAT_X=1 FULLMAG_FMR_SUPERCELL_REPEAT_Y=1 \
          python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$UNIT_FROZEN_SOURCE" && \
        FULLMAG_FMR_SUPERCELL_REPEAT_X=1 FULLMAG_FMR_SUPERCELL_REPEAT_Y=1 \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$UNIT_FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/unit/artifacts && \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$SUPERCELL_FROZEN_SOURCE" && \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$SUPERCELL_FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 3 --require-response-peak .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/unit/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh --require-min-frequency-points 3 --require-response-peak .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell/artifacts && \
        python3 scripts/verify_fem_frequency_domain_supercell_artifacts.py \
          --unit-cell .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/unit/artifacts \
          --supercell .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell/artifacts \
          --repeat-x "$FULLMAG_FMR_SUPERCELL_REPEAT_X" \
          --repeat-y "$FULLMAG_FMR_SUPERCELL_REPEAT_Y" \
          --write-report .fullmag/reports/frequency-domain-periodic-airbox-supercell-runtime/supercell_validation.v1.json'

verify-fem-frequency-domain-periodic-airbox-supercell-diagnostics-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FAST_RUNTIME_MESH=1 \
      -e FULLMAG_FMR_EQUILIBRIUM_SOURCE=provided \
      -e FULLMAG_FMR_SUPERCELL_REPEAT_X="${FULLMAG_FMR_SUPERCELL_REPEAT_X:-2}" \
      -e FULLMAG_FMR_SUPERCELL_REPEAT_Y="${FULLMAG_FMR_SUPERCELL_REPEAT_Y:-2}" \
      -e FULLMAG_FMR_MESH_ALGORITHM_3D="${FULLMAG_FMR_MESH_ALGORITHM_3D:-1}" \
      -e FULLMAG_FMR_RELAX_MAX_STEPS="${FULLMAG_FMR_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_FMR_RELAX_TOL="${FULLMAG_FMR_RELAX_TOL:-0.01}" \
      -e FULLMAG_FMR_FREQUENCIES_GHZ="${FULLMAG_FMR_FREQUENCIES_GHZ:-2.75}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-4}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-500}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-8}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime 2>/dev/null || true'\'' EXIT && \
        UNIT_FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/unit/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        SUPERCELL_FROZEN_SOURCE=.fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/supercell/mesh/periodic_antidot_frozen_magnetic_submesh.npz && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/unit/mesh && \
        mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/supercell/mesh && \
        FULLMAG_FMR_SUPERCELL_REPEAT_X=1 FULLMAG_FMR_SUPERCELL_REPEAT_Y=1 \
          python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$UNIT_FROZEN_SOURCE" && \
        set +e; \
        FULLMAG_FMR_SUPERCELL_REPEAT_X=1 FULLMAG_FMR_SUPERCELL_REPEAT_Y=1 \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$UNIT_FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/unit/artifacts; \
        UNIT_STATUS=$?; \
        set -e; \
        python3 scripts/prepare_fmr_frozen_magnetic_submesh.py --output "$SUPERCELL_FROZEN_SOURCE" && \
        set +e; \
        FULLMAG_FMR_FROZEN_MAGNETIC_SUBMESH_SOURCE="$SUPERCELL_FROZEN_SOURCE" \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/supercell/artifacts; \
        SUPERCELL_STATUS=$?; \
        set -e; \
        echo "unit_status=$UNIT_STATUS supercell_status=$SUPERCELL_STATUS" > .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/status.txt && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --allow-solve-error --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/unit/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --allow-solve-error --require-periodic-airbox-cpu-demag-solved --require-frozen-magnetic-submesh .fullmag/reports/frequency-domain-periodic-airbox-supercell-diagnostics-runtime/supercell/artifacts'

verify-fem-frequency-domain-cpu-periodic-airbox-demag-smoke-runtime cpu_threads="auto":
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-cpu-periodic-airbox-demag-smoke-runtime
    mkdir -p .fullmag/reports/frequency-domain-cpu-periodic-airbox-demag-smoke-runtime
    cpu_threads_env="${FULLMAG_CPU_THREADS:-{{cpu_threads}}}"; \
    env -u FULLMAG_FEM_EXECUTION FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FMR_DEVICE=cpu FULLMAG_CPU_THREADS="$cpu_threads_env" FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" '{{gpu_runtime_bin}}' --dev examples/fem_frequency_response_cpu_periodic_airbox_demag_smoke.py --headless --json --output-dir .fullmag/reports/frequency-domain-cpu-periodic-airbox-demag-smoke-runtime/artifacts
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-periodic-airbox-cpu-demag-solved .fullmag/reports/frequency-domain-cpu-periodic-airbox-demag-smoke-runtime/artifacts

verify-fem-frequency-domain-periodic-airbox-gpu-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_FMR_DEVICE=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FEM_GPU_DEMAG_MODE="${FULLMAG_FEM_GPU_DEMAG_MODE:-device_hypre_poisson}" \
      -e FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE="${FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE:-hybrid_cpu_poisson}" \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-auto}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD:-1.0}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS:-16}" \
      -e FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS="${FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS:-4}" \
      -e FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION="${FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION:-1.0}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_periodic_airbox_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-periodic-airbox-gpu-demag-solved .fullmag/reports/frequency-domain-periodic-airbox-gpu-runtime/artifacts'

verify-fem-frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime
    mkdir -p .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_FMR_RESPONSE_RTOL="${FULLMAG_FMR_RESPONSE_RTOL:-1e-3}" \
      -e FULLMAG_FMR_RESPONSE_MAX_ITERATIONS="${FULLMAG_FMR_RESPONSE_MAX_ITERATIONS:-8192}" \
      -e FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS="${FULLMAG_FMR_RESPONSE_RESTART_ITERATIONS:-128}" \
      -e FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL="${FULLMAG_FMR_RESPONSE_PROGRESS_INTERVAL:-128}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT:-none}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_DISABLE_THRESHOLD:-1.0}" \
      -e FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS="${FULLMAG_FMR_RESPONSE_PRECONDITIONER_AUTO_PILOT_ITERATIONS:-16}" \
      -e FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS="${FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_SWEEPS:-4}" \
      -e FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION="${FULLMAG_FMR_RESPONSE_GRAPH_PRECONDITIONER_RELAXATION:-1.0}" \
      -e FULLMAG_FMR_DEMAG_RTOL="${FULLMAG_FMR_DEMAG_RTOL:-1e-10}" \
      -e FULLMAG_FMR_DEMAG_MAX_ITERATIONS="${FULLMAG_FMR_DEMAG_MAX_ITERATIONS:-2000}" \
      -e FULLMAG_FEM_FREQUENCY_RESPONSE_CPU_GPU_PARITY_ABS_TOL="${FULLMAG_FEM_FREQUENCY_RESPONSE_CPU_GPU_PARITY_ABS_TOL:-1e-6}" \
      -e FULLMAG_FEM_FREQUENCY_RESPONSE_CPU_GPU_PARITY_REL_TOL="${FULLMAG_FEM_FREQUENCY_RESPONSE_CPU_GPU_PARITY_REL_TOL:-1e-6}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts && \
        rm -rf .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts && \
        FULLMAG_FEM_EXECUTION=cpu \
        FULLMAG_RELAX_DEVICE=cpu \
        FULLMAG_FMR_DEVICE=cpu \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_cpu_periodic_airbox_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts && \
        FULLMAG_FEM_EXECUTION=gpu \
        FULLMAG_RELAX_DEVICE=gpu \
        FULLMAG_FMR_DEVICE=gpu \
        FULLMAG_FEM_GPU_DEMAG_MODE=device_hypre_poisson \
        FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE=device_hypre_poisson \
        FULLMAG_FMR_RESPONSE_PRECONDITIONER_VARIANT=none \
        FULLMAG_FMR_PERIODIC_AIRBOX_GPU_FREQUENCIES_HZ=1.0e9 \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_periodic_airbox_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts/response/diagnostics/solver.v1.json && \
        FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE=device_hypre_poisson \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py \
          --require-production-gpu \
          --require-periodic-airbox-gpu-demag-solved \
          --compare-reference \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts && \
        python3 scripts/write_fem_gpu_poisson_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_poisson_parity.v1.json && \
        python3 scripts/verify_fem_gpu_poisson_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_poisson_parity.v1.json && \
        python3 scripts/write_fem_gpu_schur_apply_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_schur_apply_parity.v1.json && \
        python3 scripts/verify_fem_gpu_schur_apply_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_schur_apply_parity.v1.json && \
        python3 scripts/write_fem_gpu_shifted_solve_action_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/cpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu/artifacts \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_shifted_solve_action_parity.v1.json && \
        python3 scripts/verify_fem_gpu_shifted_solve_action_parity_artifact.py \
          .fullmag/reports/frequency-domain-periodic-airbox-gpu-device-poisson-parity-runtime/gpu_shifted_solve_action_parity.v1.json'

verify-fem-frequency-domain-periodic-airbox-gpu-unsupported-runtime:
    just verify-fem-frequency-domain-periodic-airbox-gpu-runtime

verify-fem-frequency-domain-static-periodic-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-static-periodic-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-static-periodic-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-static-periodic-runtime
    mkdir -p .fullmag/reports/frequency-domain-static-periodic-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-static-periodic-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_static_periodic_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-static-periodic .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts'

verify-fem-frequency-domain-gpu-free-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-free-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-free-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-free-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-free-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-free-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_free_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu .fullmag/reports/frequency-domain-gpu-free-runtime/artifacts'

verify-fem-frequency-domain-gpu-free-demag-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-free-demag-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-free-demag-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-free-demag-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-free-demag-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-free-demag-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_free_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu .fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts && \
        python3 -c '\''import json; p=".fullmag/reports/frequency-domain-gpu-free-demag-runtime/artifacts/response/diagnostics/solver.v1.json"; d=json.load(open(p)); assert d.get("resolved_execution_lane")=="production_gpu"; assert d.get("gpu_operator_solver") is True; assert "demag" in d.get("operator_terms_included", []); assert d.get("validation_fallback_used") is False'\'''

verify-fem-frequency-domain-free-demag-parity-runtime cpu_threads="auto":
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-free-demag-parity-runtime
    mkdir -p .fullmag/reports/frequency-domain-free-demag-parity-runtime/cpu .fullmag/reports/frequency-domain-free-demag-parity-runtime/gpu
    cpu_threads_env="${FULLMAG_CPU_THREADS:-{{cpu_threads}}}"; \
    env -u FULLMAG_FEM_EXECUTION FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FMR_DEVICE=cpu FULLMAG_CPU_THREADS="$cpu_threads_env" FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" '{{gpu_runtime_bin}}' --dev examples/fem_frequency_response_cpu_free_demag_smoke.py --headless --json --output-dir .fullmag/reports/frequency-domain-free-demag-parity-runtime/cpu/artifacts
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py .fullmag/reports/frequency-domain-free-demag-parity-runtime/cpu/artifacts
    cpu_threads_env="${FULLMAG_CPU_THREADS:-{{cpu_threads}}}"; \
    env -u FULLMAG_FEM_EXECUTION FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FMR_DEVICE=gpu FULLMAG_CPU_THREADS="$cpu_threads_env" FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" '{{gpu_runtime_bin}}' --dev examples/fem_frequency_response_gpu_free_demag_smoke.py --headless --json --output-dir .fullmag/reports/frequency-domain-free-demag-parity-runtime/gpu/artifacts
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --compare-reference .fullmag/reports/frequency-domain-free-demag-parity-runtime/cpu/artifacts .fullmag/reports/frequency-domain-free-demag-parity-runtime/gpu/artifacts
    python3 -c 'import json; p=".fullmag/reports/frequency-domain-free-demag-parity-runtime/gpu/artifacts/response/diagnostics/solver.v1.json"; d=json.load(open(p)); assert d.get("gpu_operator_solver") is True; assert "demag" in d.get("operator_terms_included", [])'

verify-fem-frequency-domain-gpu-static-periodic-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-static-periodic-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-static-periodic-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-static-periodic-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-static-periodic-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-static-periodic-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_static_periodic_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-static-periodic .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts'

verify-fem-frequency-domain-cpu-floquet-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-cpu-floquet-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-cpu-floquet-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-cpu-floquet-runtime
    mkdir -p .fullmag/reports/frequency-domain-cpu-floquet-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_FMR_DEVICE=cpu \
      -e FULLMAG_FMR_FLOQUET_KX_RAD_PER_M=1000000 \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-cpu-floquet-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_floquet_no_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-floquet-phase-projection .fullmag/reports/frequency-domain-cpu-floquet-runtime/artifacts'

verify-fem-frequency-domain-gpu-floquet-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-floquet-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-floquet-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-floquet-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FMR_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_floquet_no_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/magnetic_response_sweep.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/frequency_points/frequency_0000.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/response/field_payloads.zarr/frequency_0000/vector_xyz_complex/0.0.0 && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-floquet-phase-projection .fullmag/reports/frequency-domain-gpu-floquet-runtime/artifacts'

verify-fem-frequency-domain-gpu-floquet-airbox-unsupported-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_FMR_FLOQUET_KX_RAD_PER_M=1000000 \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts && \
        set +e; \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_floquet_airbox_unsupported_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts; \
        set -e; \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts/response/progress.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts/response/diagnostics/solver.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts/mesh/periodic_pairs.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-floquet-airbox-gpu-unsupported --allow-unavailable .fullmag/reports/frequency-domain-gpu-floquet-airbox-unsupported-runtime/artifacts'

verify-fem-frequency-domain-gpu-floquet-reciprocal-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime
    mkdir -p .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime 2>/dev/null || true'\'' EXIT && \
        rm -rf .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts && \
        rm -rf .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts && \
        FULLMAG_FMR_FLOQUET_KX_RAD_PER_M=1000000 \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_floquet_no_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts && \
        FULLMAG_FMR_FLOQUET_KX_RAD_PER_M=-1000000 \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_frequency_response_gpu_floquet_no_demag_smoke.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts/response/magnetic_response_sweep.v2.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts/frequency_domain/manifest.v1.json && \
        test -f .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts/frequency_domain/manifest.v1.json && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-floquet-phase-projection .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-floquet-phase-projection .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts && \
        python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-floquet-phase-projection --compare-floquet-reciprocal-reference .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/negative-k/artifacts .fullmag/reports/frequency-domain-gpu-floquet-reciprocal-runtime/positive-k/artifacts'

verify-fem-frequency-domain-gpu-static-periodic-parity-runtime:
    just verify-fem-frequency-domain-static-periodic-runtime
    just verify-fem-frequency-domain-gpu-static-periodic-runtime
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-static-periodic --compare-reference .fullmag/reports/frequency-domain-static-periodic-runtime/artifacts .fullmag/reports/frequency-domain-gpu-static-periodic-runtime/artifacts

verify-fem-frequency-domain-shared-domain-static-periodic-parity-runtime cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    rm -rf .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime
    mkdir -p .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/cpu .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/gpu
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    env -u FULLMAG_FEM_EXECUTION FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FMR_DEVICE=cpu FULLMAG_CPU_THREADS="$cpu_threads_env" FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" '{{gpu_runtime_bin}}' --dev examples/fem_frequency_response_shared_domain_static_periodic_smoke.py --headless --json --output-dir .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/cpu/artifacts
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-static-periodic .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/cpu/artifacts
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    env -u FULLMAG_FEM_EXECUTION FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FMR_DEVICE=gpu FULLMAG_CPU_THREADS="$cpu_threads_env" FULLMAG_GMSH_THREADS="${FULLMAG_GMSH_THREADS:-1}" '{{gpu_runtime_bin}}' --dev examples/fem_frequency_response_shared_domain_static_periodic_smoke.py --headless --json --output-dir .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/gpu/artifacts
    python3 scripts/verify_fem_frequency_domain_runtime_artifacts.py --require-production-gpu --require-static-periodic --compare-reference .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/cpu/artifacts .fullmag/reports/frequency-domain-shared-domain-static-periodic-parity-runtime/gpu/artifacts

verify-fem-relaxation-runtime:
    bash scripts/verify_fem_relaxation_runtime.sh

verify-fem-preview-surface-matrix:
    if [ -z "${FULLMAG_MATRIX_PYTHON:-}" ]; then just ensure-python; fi
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" -m unittest scripts/test_verify_fem_preview_surface_matrix.py
    just ensure-managed-fem-runtime
    just build-static-control-room
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py

verify-fem-preview-energy-qualification:
    if [ -z "${FULLMAG_MATRIX_PYTHON:-}" ]; then just ensure-python; fi
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" -m unittest scripts/test_verify_fem_preview_surface_matrix.py
    just ensure-managed-fem-runtime
    just build-static-control-room
    rm -rf .fullmag/reports/fem-preview-energy-qualification
    mkdir -p .fullmag/reports/fem-preview-energy-qualification
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_TASK5_ENERGY_QUALIFICATION=dg0_ms FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py --api-port 18211 --repeats 1 --mode full_cache --cadence 10 --surface interactive_no_browser --skip-retention-proof --report-dir .fullmag/reports/fem-preview-energy-qualification/dg0-ms
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_TASK5_ENERGY_QUALIFICATION=uniaxial FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py --api-port 18212 --repeats 1 --mode full_cache --cadence 10 --surface interactive_no_browser --skip-retention-proof --report-dir .fullmag/reports/fem-preview-energy-qualification/uniaxial
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_TASK5_ENERGY_QUALIFICATION=cubic FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py --api-port 18213 --repeats 1 --mode full_cache --cadence 10 --surface interactive_no_browser --skip-retention-proof --report-dir .fullmag/reports/fem-preview-energy-qualification/cubic
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_TASK5_ENERGY_QUALIFICATION=interfacial_dmi FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py --api-port 18214 --repeats 1 --mode full_cache --cadence 10 --surface interactive_no_browser --skip-retention-proof --report-dir .fullmag/reports/fem-preview-energy-qualification/interfacial-dmi
    matrix_python="${FULLMAG_MATRIX_PYTHON:-{{repo_python}}}"; FULLMAG_TASK5_ENERGY_QUALIFICATION=bulk_dmi FULLMAG_MATRIX_PYTHON="$matrix_python" "$matrix_python" scripts/verify_fem_preview_surface_matrix.py --api-port 18215 --repeats 1 --mode full_cache --cadence 10 --surface interactive_no_browser --skip-retention-proof --report-dir .fullmag/reports/fem-preview-energy-qualification/bulk-dmi

verify-fem-preview-json-roundtrip-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-api terminal_preview_json_transport_preserves_f64_bits -- --nocapture'

verify-fem-mixed-wire-cli-contract:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'cd /workspace && FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-cli --features "cuda fem-gpu" python_bridge::tests::mixed_wire_ -- --nocapture'

verify-fem-preparation-clock-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-cli simulation_preparation::tests::backward_wall_clock_adjustment_preserves_raw_time_and_monotonic_ordering -- --exact --nocapture'

verify-fem-preparation-api-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-api router_v2::tests::simulation_preparation_preserves_backward_clock_adjustment_evidence -- --exact --nocapture'

verify-fem-mesh-space-preparation-contract:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose run --rm --no-deps fem-cpu bash -lc 'set -euo pipefail; cd /workspace; build_root="${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/fem-mesh-space-preparation"; build_dir="$build_root/native"; cargo_target="$build_root/cargo-target"; mkdir -p "$build_root"; cmake -S native -B "$build_dir" -DFULLMAG_ENABLE_CUDA=OFF -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build "$build_dir" --target fem_mesh_space_preparation_contract; ctest --test-dir "$build_dir/backends/fem" --output-on-failure --no-tests=error -R "^fem_mesh_space_preparation_contract$"; FULLMAG_FEM_LIB_DIR="$build_dir/backends/fem" LD_LIBRARY_PATH="$build_dir/backends/fem:/opt/fullmag-deps/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" CARGO_TARGET_DIR="$cargo_target" CARGO_INCREMENTAL=0 cargo +nightly test -p fullmag-runner --features fem-native native_fem::mesh_preparation::tests::runner_preparation_exercises_native_mesh_space_abi -- --exact --nocapture'

verify-fem-preview-callback-source-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'FULLMAG_USE_MFEM_STACK=ON cargo +nightly test -p fullmag-runner --features fem-gpu tests::fem_preview_materialization_stays_outside_callback_deadline -- --exact --nocapture'

verify-fem-crossover-selection-persistence-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'set -e; cd /workspace; export FULLMAG_USE_MFEM_STACK=ON; cargo +nightly test -p fullmag-runner --features fem-gpu solver_runtime::fem_selection::tests::retained_resolver_uses_the_canonical_effective_request_collision_matrix -- --exact --nocapture; cargo +nightly test -p fullmag-runner --features fem-gpu interactive_runtime::tests::persistent_fem_runtime_keeps_resolved_crossover_after_profile_mutation_and_removal -- --exact --nocapture; cargo +nightly test -p fullmag-runner --features fem-gpu --test backend_source_layout_contract task15_crossover_capability_json_and_adr_match_the_ignored_identity_input_boundary -- --exact --nocapture'

verify-fem-preview-review-unit-contract:
    docker compose --profile fem-gpu run --rm --no-deps fem-gpu bash -lc 'set -e; export FULLMAG_USE_MFEM_STACK=ON; cargo +nightly test -p fullmag-api session::tests::terminal_preview_json_transport_preserves_f64_bits -- --exact --nocapture; cargo +nightly test -p fullmag-cli orchestrator::tests::wait_for_solve_command_classification_handles_compute_fields_and_run -- --exact --nocapture; cargo +nightly test -p fullmag-cli simulation_preparation::tests::backward_wall_clock_adjustment_preserves_raw_time_and_monotonic_ordering -- --exact --nocapture; cargo +nightly test -p fullmag-api router_v2::tests::simulation_preparation_preserves_backward_clock_adjustment_evidence -- --exact --nocapture; cargo +nightly test -p fullmag-api router_v2::tests::v2_energy_density_meta_exposes_fem_nodal_projection_location -- --exact --nocapture; cargo +nightly test -p fullmag-api router_v2::tests::v2_optional_field_materialization_pending_and_error_preserve_solver_and_last_good_data -- --exact --nocapture; cargo +nightly test -p fullmag-plan tests::fem_cpu_exchange_and_zeeman_plan_preserves_conformal_dg0_ms -- --exact --nocapture; cargo +nightly test -p fullmag-plan tests::fem_planner_elementwise_material_legality_distinguishes_a_from_ms -- --exact --nocapture; cargo +nightly test -p fullmag-api snapshot_terminal_cache_wins_equal_provenance_conflict_with_active_preview -- --nocapture; cargo +nightly test -p fullmag-api field_frame_terminal_cache_wins_equal_provenance_conflict_with_runtime_preview -- --nocapture; cargo +nightly test -p fullmag-api effective_field_source_tracks_shared_latest_preview_precedence_without_revision_churn -- --nocapture; cargo +nightly test -p fullmag-api field_frame_terminal_cache_wins_equal_generation_in_vector_route_body -- --nocapture; cargo +nightly test -p fullmag-api cached_preview_merge_is_idempotent_and_accepts_only_newer_generation -- --nocapture; cargo +nightly test -p fullmag-cli merge_pending_publish_payload_canonicalizes_carried_active_from_terminal_cache -- --nocapture; cargo +nightly test -p fullmag-runner --features fem-gpu tests::fem_preview_materialization_stays_outside_callback_deadline -- --exact --nocapture; cargo +nightly test -p fullmag-runner --features fem-gpu task5_ -- --nocapture'

verify-fem-relaxation-convergence:
    FULLMAG_RELAX_MAX_STEPS="${FULLMAG_RELAX_MAX_STEPS:-16}" \
    FULLMAG_FEM_RELAXATION_MIN_STEPS="${FULLMAG_FEM_RELAXATION_MIN_STEPS:-16}" \
    FULLMAG_FEM_RELAXATION_MIN_RELATIVE_ENERGY_DECREASE="${FULLMAG_FEM_RELAXATION_MIN_RELATIVE_ENERGY_DECREASE:-1e-2}" \
    FULLMAG_FEM_RELAXATION_MAX_FINAL_TORQUE_GROWTH_FACTOR="${FULLMAG_FEM_RELAXATION_MAX_FINAL_TORQUE_GROWTH_FACTOR:-1.25}" \
    bash scripts/verify_fem_relaxation_runtime.sh

verify-fem-periodic-antidot-relaxation-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-periodic-antidot-relaxation-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-relaxation-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-periodic-antidot-relaxation-runtime
    mkdir -p .fullmag/reports/fem-periodic-antidot-relaxation-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_PBC_RELAX_MIN_STEPS="${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" \
      -e FULLMAG_PBC_RELAX_Z_PADDING_REPORT="${FULLMAG_PBC_RELAX_Z_PADDING_REPORT:-}" \
      -e FULLMAG_PBC_RELAX_SUPERCELL_REPORT="${FULLMAG_PBC_RELAX_SUPERCELL_REPORT:-}" \
      -e FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT="${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-relaxation-runtime 2>/dev/null || true'\'' EXIT && \
        for scenario_script in \
          exchange_coupled:examples/fem_periodic_antidot_relax_exchange_coupled.py \
          air_gap:examples/fem_periodic_antidot_relax_air_gap.py; do \
          scenario="${scenario_script%%:*}" && \
          script="${scenario_script#*:}" && \
          rm -rf ".fullmag/reports/fem-periodic-antidot-relaxation-runtime/$scenario/artifacts" && \
          mkdir -p ".fullmag/reports/fem-periodic-antidot-relaxation-runtime/$scenario" && \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            "$script" \
            --backend fem \
            --headless \
            --json \
            --output-dir ".fullmag/reports/fem-periodic-antidot-relaxation-runtime/$scenario/artifacts" \
            2>&1 | tee ".fullmag/reports/fem-periodic-antidot-relaxation-runtime/$scenario/runtime.log"; \
          validation_args=( \
            ".fullmag/reports/fem-periodic-antidot-relaxation-runtime/$scenario/runtime.log" \
            --scenario "$scenario" \
            --engine cpu \
            --algorithm projected_gradient_bb \
            --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" \
          ); \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_Z_PADDING_REPORT:-}" ]; then \
            validation_args+=(--require-z-padding-report "$FULLMAG_PBC_RELAX_Z_PADDING_REPORT"); \
          fi; \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_SUPERCELL_REPORT:-}" ]; then \
            validation_args+=(--require-supercell-report "$FULLMAG_PBC_RELAX_SUPERCELL_REPORT"); \
          fi; \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" ]; then \
            validation_args+=(--require-repeated-state-supercell-report "$FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT"); \
          fi; \
          python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py "${validation_args[@]}"; \
        done'

verify-fem-periodic-antidot-relaxation-gpu-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime
    mkdir -p .fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FEM_MFEM_DEVICE=cuda \
      -e FULLMAG_FEM_GPU_DEMAG_MODE=device_hypre_poisson \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_PBC_RELAX_MIN_STEPS="${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" \
      -e FULLMAG_PBC_RELAX_Z_PADDING_REPORT="${FULLMAG_PBC_RELAX_Z_PADDING_REPORT:-}" \
      -e FULLMAG_PBC_RELAX_SUPERCELL_REPORT="${FULLMAG_PBC_RELAX_SUPERCELL_REPORT:-}" \
      -e FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT="${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime 2>/dev/null || true'\'' EXIT && \
        for scenario_script in \
          exchange_coupled:examples/fem_periodic_antidot_relax_exchange_coupled.py \
          air_gap:examples/fem_periodic_antidot_relax_air_gap.py; do \
          scenario="${scenario_script%%:*}" && \
          script="${scenario_script#*:}" && \
          rm -rf ".fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime/$scenario/artifacts" && \
          mkdir -p ".fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime/$scenario" && \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            "$script" \
            --backend fem \
            --headless \
            --json \
            --output-dir ".fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime/$scenario/artifacts" \
            2>&1 | tee ".fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime/$scenario/runtime.log"; \
          validation_args=( \
            ".fullmag/reports/fem-periodic-antidot-relaxation-gpu-runtime/$scenario/runtime.log" \
            --scenario "$scenario" \
            --engine gpu \
            --algorithm projected_gradient_bb \
            --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" \
          ); \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_Z_PADDING_REPORT:-}" ]; then \
            validation_args+=(--require-z-padding-report "$FULLMAG_PBC_RELAX_Z_PADDING_REPORT"); \
          fi; \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_SUPERCELL_REPORT:-}" ]; then \
            validation_args+=(--require-supercell-report "$FULLMAG_PBC_RELAX_SUPERCELL_REPORT"); \
          fi; \
          if [ "$scenario" = exchange_coupled ] && [ -n "${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" ]; then \
            validation_args+=(--require-repeated-state-supercell-report "$FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT"); \
          fi; \
          python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py "${validation_args[@]}"; \
        done'

verify-fem-static-pbc-demag-uniform-slab-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime
    mkdir -p .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime 2>/dev/null || true'\'' EXIT && \
        mkdir -p .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/cpu && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_periodic_uniform_slab_relax_exchange_coupled.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/cpu/artifacts \
          2>&1 | tee .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/cpu/runtime.log'
    python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/cpu/runtime.log --scenario uniform_slab --engine cpu --algorithm projected_gradient_bb --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}"
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=gpu \
      -e FULLMAG_RELAX_DEVICE=gpu \
      -e FULLMAG_FEM_MFEM_DEVICE=cuda \
      -e FULLMAG_FEM_GPU_DEMAG_MODE=device_hypre_poisson \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime 2>/dev/null || true'\'' EXIT && \
        mkdir -p .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/gpu && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_periodic_uniform_slab_relax_exchange_coupled.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/gpu/artifacts \
          2>&1 | tee .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/gpu/runtime.log'
    python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py .fullmag/reports/fem-static-pbc-demag-uniform-slab-runtime/gpu/runtime.log --scenario uniform_slab --engine gpu --algorithm projected_gradient_bb --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}"

verify-fem-static-pbc-demag-equilibrium-runtime:
    test -n "${FULLMAG_PBC_RELAX_Z_PADDING_REPORT:-}" || (echo "FULLMAG_PBC_RELAX_Z_PADDING_REPORT must point to fem_static_pbc_z_padding_validation.v1 before strict M5 equilibrium verification" >&2; exit 2)
    if [ -z "${FULLMAG_PBC_RELAX_SUPERCELL_REPORT:-}" ] && [ -z "${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" ]; then echo "FULLMAG_PBC_RELAX_SUPERCELL_REPORT or FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT must point to fem_static_pbc_supercell_validation.v1 before strict M5 equilibrium verification" >&2; exit 2; fi
    if [ -n "${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT:-}" ]; then test -f "${FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT}" || (echo "FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT must point to an existing repeated-state fem_static_pbc_supercell_validation.v1 report" >&2; exit 2); fi
    just verify-fem-periodic-antidot-relaxation-runtime
    just verify-fem-periodic-antidot-relaxation-gpu-runtime

verify-fem-static-pbc-demag-equilibrium-repeated-state-runtime:
    just verify-fem-static-pbc-demag-uniform-slab-runtime
    just verify-fem-static-pbc-demag-z-padding-runtime
    just prepare-fem-static-pbc-demag-supercell-runtime-artifacts
    just write-fem-static-pbc-demag-supercell-central-cell-artifact-auto .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts 3 3
    just write-fem-static-pbc-demag-supercell-diagnostic-report .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts 3 3 .fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_validation.v1.json
    just verify-fem-static-pbc-demag-supercell-repeated-state-runtime-from-prepared
    FULLMAG_PBC_RELAX_Z_PADDING_REPORT=.fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/z_padding_validation.v1.json FULLMAG_PBC_RELAX_REPEATED_STATE_SUPERCELL_REPORT=.fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/reports/supercell_validation.v1.json just verify-fem-static-pbc-demag-equilibrium-runtime

verify-fem-static-pbc-demag-z-padding-runtime:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-static-pbc-demag-z-padding-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-z-padding-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-static-pbc-demag-z-padding-runtime
    mkdir -p .fullmag/reports/fem-static-pbc-demag-z-padding-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-z-padding-runtime 2>/dev/null || true'\'' EXIT && \
        for run_script in \
          candidate:examples/fem_periodic_antidot_relax_exchange_coupled.py \
          reference:examples/fem_periodic_antidot_relax_exchange_coupled_z_padding_reference.py; do \
          run_name="${run_script%%:*}" && \
          script="${run_script#*:}" && \
          rm -rf ".fullmag/reports/fem-static-pbc-demag-z-padding-runtime/$run_name/artifacts" && \
          mkdir -p ".fullmag/reports/fem-static-pbc-demag-z-padding-runtime/$run_name" && \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            "$script" \
            --backend fem \
            --headless \
            --json \
            --output-dir ".fullmag/reports/fem-static-pbc-demag-z-padding-runtime/$run_name/artifacts" \
            2>&1 | tee ".fullmag/reports/fem-static-pbc-demag-z-padding-runtime/$run_name/runtime.log"; \
        done'
    just verify-fem-static-pbc-demag-z-padding-artifacts .fullmag/reports/fem-static-pbc-demag-z-padding-runtime/reference/artifacts .fullmag/reports/fem-static-pbc-demag-z-padding-runtime/candidate/artifacts .fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/z_padding_validation.v1.json

prepare-fem-static-pbc-demag-supercell-runtime-artifacts:
    just ensure-managed-fem-runtime
    if [ -d .fullmag/reports/fem-static-pbc-demag-supercell-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-supercell-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-static-pbc-demag-supercell-runtime
    mkdir -p .fullmag/reports/fem-static-pbc-demag-supercell-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-supercell-runtime 2>/dev/null || true'\'' EXIT && \
        for run_script in \
          unit:examples/fem_periodic_antidot_relax_exchange_coupled.py \
          supercell:examples/fem_periodic_antidot_relax_exchange_coupled_supercell_3x3.py; do \
          run_name="${run_script%%:*}" && \
          script="${run_script#*:}" && \
          rm -rf ".fullmag/reports/fem-static-pbc-demag-supercell-runtime/$run_name/artifacts" && \
          mkdir -p ".fullmag/reports/fem-static-pbc-demag-supercell-runtime/$run_name" && \
          .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
            "$script" \
            --backend fem \
            --headless \
            --json \
            --output-dir ".fullmag/reports/fem-static-pbc-demag-supercell-runtime/$run_name/artifacts" \
            2>&1 | tee ".fullmag/reports/fem-static-pbc-demag-supercell-runtime/$run_name/runtime.log"; \
        done'
    test -d .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts
    test -d .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts
    python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/runtime.log --scenario exchange_coupled --engine cpu --algorithm projected_gradient_bb --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}"
    python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/runtime.log --scenario exchange_coupled --engine cpu --algorithm projected_gradient_bb --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" --supercell-repeat 3 3

verify-fem-static-pbc-demag-supercell-runtime:
    just prepare-fem-static-pbc-demag-supercell-runtime-artifacts
    just write-fem-static-pbc-demag-supercell-central-cell-artifact-auto .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts 3 3
    just verify-fem-static-pbc-demag-supercell-artifacts .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts 3 3 .fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_validation.v1.json

verify-fem-static-pbc-demag-supercell-repeated-state-runtime:
    just prepare-fem-static-pbc-demag-supercell-runtime-artifacts
    just verify-fem-static-pbc-demag-supercell-repeated-state-runtime-from-prepared

verify-fem-static-pbc-demag-supercell-repeated-state-runtime-from-prepared:
    just write-fem-static-pbc-demag-repeated-unit-initial-state .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts .fullmag/reports/fem-static-pbc-demag-supercell-runtime/supercell/artifacts 3 3 .fullmag/reports/fem-static-pbc-demag-supercell-runtime/states/m_repeated_unit.json .fullmag/reports/fem-static-pbc-demag-supercell-runtime/states/m_repeated_unit.report.json "${FULLMAG_PBC_RELAX_REPEATED_STATE_MAX_NEAREST_DISTANCE_M:-1e-12}" linear_tetrahedral_interpolation
    if [ -d .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime ]; then docker compose --profile fem-gpu run --rm -e FULLMAG_HOST_UID="$(id -u)" -e FULLMAG_HOST_GID="$(id -g)" fem-gpu bash -lc 'cd /workspace && chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime 2>/dev/null || true'; fi
    rm -rf .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime
    mkdir -p .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_ARTIFACT_FIELD_STORAGE=json \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION=cpu \
      -e FULLMAG_RELAX_DEVICE=cpu \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      -e FULLMAG_GMSH_THREADS="${FULLMAG_PBC_RELAX_GMSH_THREADS:-1}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'set -euo pipefail && cd /workspace && \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime 2>/dev/null || true'\'' EXIT && \
        mkdir -p .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/fem_periodic_antidot_relax_exchange_coupled_supercell_3x3.py \
          --backend fem \
          --headless \
          --json \
          --initial-magnetization-state .fullmag/reports/fem-static-pbc-demag-supercell-runtime/states/m_repeated_unit.json \
          --output-dir .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/artifacts \
          2>&1 | tee .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/runtime.log'
    python3 scripts/validate_fem_periodic_antidot_relaxation_artifacts.py .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/runtime.log --scenario exchange_coupled --engine cpu --algorithm projected_gradient_bb --min-steps "${FULLMAG_PBC_RELAX_MIN_STEPS:-4}" --supercell-repeat 3 3 --require-initial-magnetization-state-override
    just write-fem-static-pbc-demag-supercell-central-cell-artifact-auto .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/artifacts 3 3
    just write-fem-static-pbc-demag-supercell-repeated-state-initial-operator-diagnostic-report .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/artifacts 3 3 .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/reports/supercell_interpolated_initial_operator_validation.v1.json
    just verify-fem-static-pbc-demag-supercell-interpolated-artifacts .fullmag/reports/fem-static-pbc-demag-supercell-runtime/unit/artifacts .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/supercell/artifacts 3 3 .fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/reports/supercell_validation.v1.json

verify-fem-static-pbc-demag-z-padding-artifacts reference candidate report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/z_padding_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py z-padding --reference "{{reference}}" --candidate "{{candidate}}" --report "{{report}}"

verify-fem-static-pbc-demag-supercell-artifacts unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --report "{{report}}"

verify-fem-static-pbc-demag-supercell-initial-state-artifacts unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_initial_state_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --state initial --report "{{report}}"

write-fem-static-pbc-demag-supercell-diagnostic-report unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py --allow-failed-status supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --report "{{report}}"

write-fem-static-pbc-demag-supercell-interpolated-diagnostic-report unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_interpolated_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py --allow-failed-status supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --include-interpolated-comparison --report "{{report}}"

verify-fem-static-pbc-demag-supercell-interpolated-artifacts unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/reports/supercell_interpolated_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --accept-interpolated-comparison --report "{{report}}"

verify-fem-static-pbc-demag-supercell-repeated-state-initial-operator-artifacts unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/reports/supercell_interpolated_initial_operator_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --unit-state final --supercell-state initial --accept-interpolated-comparison --report "{{report}}"

write-fem-static-pbc-demag-supercell-repeated-state-initial-operator-diagnostic-report unit_cell supercell repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-supercell-repeated-state-runtime/reports/supercell_interpolated_initial_operator_validation.v1.json":
    python3 scripts/compare_fem_static_pbc_equilibrium_artifacts.py --allow-failed-status supercell --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --unit-state final --supercell-state initial --accept-interpolated-comparison --report "{{report}}"

write-fem-static-pbc-demag-repeated-unit-initial-state unit_cell supercell repeat_x repeat_y output=".fullmag/reports/fem-static-pbc-demag-supercell-runtime/states/m_repeated_unit.json" report=".fullmag/reports/fem-static-pbc-demag-supercell-runtime/states/m_repeated_unit.report.json" max_nearest_distance_m="1e-12" mapping_mode="nearest":
    python3 scripts/write_fem_static_pbc_repeated_unit_initial_state.py --unit-cell "{{unit_cell}}" --supercell "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --output "{{output}}" --report "{{report}}" --max-nearest-distance-m "{{max_nearest_distance_m}}" --mapping-mode "{{mapping_mode}}"

write-fem-static-pbc-demag-tiled-supercell-fixture unit_cell output repeat_x repeat_y:
    python3 scripts/write_fem_static_pbc_tiled_supercell_artifact.py --unit-cell "{{unit_cell}}" --output "{{output}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}"

verify-fem-static-pbc-demag-tiled-supercell-fixture unit_cell output repeat_x repeat_y report=".fullmag/reports/fem-static-pbc-demag-tiled-supercell-fixture/reports/supercell_validation.v1.json":
    just write-fem-static-pbc-demag-tiled-supercell-fixture "{{unit_cell}}" "{{output}}" "{{repeat_x}}" "{{repeat_y}}"
    just verify-fem-static-pbc-demag-supercell-artifacts "{{unit_cell}}" "{{output}}" "{{repeat_x}}" "{{repeat_y}}" "{{report}}"
    just verify-fem-static-pbc-demag-supercell-initial-state-artifacts "{{unit_cell}}" "{{output}}" "{{repeat_x}}" "{{repeat_y}}" ".fullmag/reports/fem-static-pbc-demag-tiled-supercell-fixture/reports/supercell_initial_state_validation.v1.json"

write-fem-static-pbc-demag-supercell-central-cell-artifact supercell repeat_x repeat_y magnetic_node_indices field_cell_indices central_cell_demag_energy_j central_cell_torque_apm:
    python3 scripts/write_fem_static_pbc_supercell_central_cell_artifact.py "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --magnetic-node-indices "{{magnetic_node_indices}}" --field-cell-indices "{{field_cell_indices}}" --central-cell-demag-energy-j "{{central_cell_demag_energy_j}}" --central-cell-torque-apm "{{central_cell_torque_apm}}"

write-fem-static-pbc-demag-supercell-central-cell-artifact-auto supercell repeat_x repeat_y:
    python3 scripts/write_fem_static_pbc_supercell_central_cell_artifact.py "{{supercell}}" --repeat-x "{{repeat_x}}" --repeat-y "{{repeat_y}}" --auto-central-cell-indices --auto-central-cell-scalars

verify-fem-relaxation-cpu-gpu-consistency-smoke:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports
    docker compose --profile fem-gpu run --rm \
      -v "$(readlink -f .fullmag/runtimes/fem-gpu-host):/workspace/.fullmag/runtimes/fem-gpu-host:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/local/bin/python3 \
      -e FULLMAG_BENCH_INTEGRATORS="${FULLMAG_BENCH_INTEGRATORS:-heun}" \
      -e FULLMAG_BENCH_RELAX_ALGORITHMS="${FULLMAG_BENCH_RELAX_ALGORITHMS:-llg_overdamped,projected_gradient_bb,nonlinear_cg}" \
      -e FULLMAG_BENCH_STEPS="${FULLMAG_BENCH_STEPS:-16}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-300}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-30}" \
      -e FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE_T="${FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE_T:-1e-4}" \
      -e FULLMAG_BENCH_OUTPUT="${FULLMAG_BENCH_OUTPUT:-.fullmag/reports/fullmag_relaxation_cpu_gpu_consistency_smoke.csv}" \
      -e FULLMAG_BENCH_SUMMARY="${FULLMAG_BENCH_SUMMARY:-.fullmag/reports/fullmag_relaxation_cpu_gpu_consistency_smoke_summary.json}" \
      -e FULLMAG_BENCH_DOMAIN_HMAX="${FULLMAG_BENCH_DOMAIN_HMAX:-250e-9}" \
      -e FULLMAG_BENCH_AIRBOX_HMAX="${FULLMAG_BENCH_AIRBOX_HMAX:-500e-9}" \
      fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/fem_gpu_benchmark.py \
        --box500-airbox-exchange-only-preset \
        --integrators "$FULLMAG_BENCH_INTEGRATORS" \
        --relax-algorithms "$FULLMAG_BENCH_RELAX_ALGORITHMS" \
        --steps "$FULLMAG_BENCH_STEPS" \
        --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
        --cpu-gpu-energy-rtol "$FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL" \
        --cpu-gpu-energy-atol "$FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J" \
        --cpu-gpu-torque-rtol "$FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL" \
        --relax-torque-tolerance-t "$FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE_T" \
        --output "$FULLMAG_BENCH_OUTPUT" \
        --cpu-gpu-summary-output "$FULLMAG_BENCH_SUMMARY" \
        --quiet-json-summary \
        --require-cpu-gpu-consistency'

verify-fem-relaxation-consistency-semantics:
    docker compose --profile fem-gpu run --rm --no-deps \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      fem-gpu bash -lc 'set -euo pipefail; cd /workspace; python3 scripts/verify_fem_relaxation_consistency_semantics.py'

# Same-tolerance direct-minimizer qualification.  The source semantics and
# synthetic contract run before the managed gate; missing immutable v2 mesh
# assets or an unavailable managed runtime fail closed rather than producing a
# coverage-only claim.
verify-fem-relaxation-equilibrium-parity:
    PYTHONDONTWRITEBYTECODE=1 python3 scripts/verify_fem_relaxation_equilibrium_parity_semantics.py
    TMPDIR=${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/tmp/fem-t4-test-tmp PYTHONDONTWRITEBYTECODE=1 python3 -m pytest -q scripts/test_validate_fem_relaxation_equilibrium_parity.py --capture=sys
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports/fem-relaxation-equilibrium-parity
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
      test -x "$runtime_root/bin/fullmag-fem-gpu"; \
      test -f "$runtime_root/manifest.json"; \
      scope="${FULLMAG_EQUILIBRIUM_SCOPE:-coarse,medium,fine}"; \
      repeat="${FULLMAG_EQUILIBRIUM_REPEAT:-5}"; \
      timeout="${FULLMAG_EQUILIBRIUM_CASE_TIMEOUT_S:-3600}"; \
      case "$scope" in coarse|coarse,medium,fine) ;; *) echo "FULLMAG_EQUILIBRIUM_SCOPE must be coarse or coarse,medium,fine" >&2; exit 2 ;; esac; \
      case "$repeat" in ''|*[!0-9]*) echo "FULLMAG_EQUILIBRIUM_REPEAT must be a positive integer" >&2; exit 2 ;; esac; \
      test "$repeat" -ge 1; \
      docker compose --profile fem-gpu run --rm \
        -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
        -e PYTHONPATH=/workspace/packages/fullmag-py/src \
        -e FULLMAG_PYTHON=/usr/bin/python3 \
        -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
        -e FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY=raw_tangent_gradient \
        -e FULLMAG_GMSH_THREADS=1 \
        fem-gpu bash -lc 'cd /workspace && \
          python3 scripts/analysis/fem_gpu_benchmark.py \
            --equilibrium-suite examples/assets/fem_performance/equilibrium_qualification_suite_v1.json \
            --meshes '"$scope"' \
            --scenarios box500_airbox_exchange_only,box500_airbox_exchange_demag \
            --relax-algorithms projected_gradient_bb,nonlinear_cg \
            --backends cpu,gpu \
            --demag-solver CG \
            --demag-preconditioner AMG \
            --demag-rtol 1e-12 \
            --demag-amg-relax-types 6 \
            --demag-amg-coarsenings 8 \
            --demag-amg-interpolations 6 \
            --demag-amg-aggressive-coarsenings 1 \
            --relax-torque-tolerance-apm 8000 \
            --steps 50000 \
            --repeat '"$repeat"' \
            --case-timeout-s '"$timeout"' \
            --gpu-warmup \
            --capture-final-magnetization \
            --require-stable-solver-mesh \
            --require-equilibrium-parity \
            --equilibrium-parity-output .fullmag/reports/fem-relaxation-equilibrium-parity/summary.json \
            --output .fullmag/reports/fem-relaxation-equilibrium-parity/rows.csv \
            --cpu-gpu-summary-output .fullmag/reports/fem-relaxation-equilibrium-parity/benchmark-summary.json \
            --quiet-json-summary'; \
      python3 scripts/validate_fem_relaxation_equilibrium_parity.py \
        .fullmag/reports/fem-relaxation-equilibrium-parity/rows.csv \
        --output .fullmag/reports/fem-relaxation-equilibrium-parity/summary-revalidated.json \
        --require-equilibrium-parity \
        --equilibrium-suite examples/assets/fem_performance/equilibrium_qualification_suite_v1.json \
        --scope "$scope" \
        --expected-repeat-count "$repeat"

capture-fem-task8-qualification-identity:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports/task8-qualification
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DOMAIN_HMAX="${FULLMAG_BENCH_DOMAIN_HMAX:-250e-9}" \
      -e FULLMAG_BENCH_AIRBOX_HMAX="${FULLMAG_BENCH_AIRBOX_HMAX:-500e-9}" \
      -e FULLMAG_BENCH_INTEGRATORS="${FULLMAG_BENCH_INTEGRATORS:-heun}" \
      -e FULLMAG_BENCH_RELAX_ALGORITHMS="${FULLMAG_BENCH_RELAX_ALGORITHMS:-llg_overdamped,projected_gradient_bb,nonlinear_cg}" \
      -e FULLMAG_BENCH_DEMAG_SOLVERS="${FULLMAG_BENCH_DEMAG_SOLVERS:-CG}" \
      -e FULLMAG_BENCH_DEMAG_PRECONDITIONERS="${FULLMAG_BENCH_DEMAG_PRECONDITIONERS:-AMG,JACOBI}" \
      -e FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES="${FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES:-18}" \
      -e FULLMAG_BENCH_DEMAG_AMG_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_COARSENINGS:-8}" \
      -e FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS="${FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS:-6}" \
      -e FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS:-1}" \
      -e FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS="${FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS:-}" \
      -e FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS="${FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS:-}" \
      -e FULLMAG_BENCH_STEPS="${FULLMAG_BENCH_STEPS:-32}" \
      -e FULLMAG_BENCH_REPEAT="${FULLMAG_BENCH_REPEAT:-5}" \
      -e FULLMAG_BENCH_THREAD_COUNTS="${FULLMAG_BENCH_THREAD_COUNTS:-1}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-600}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-30}" \
      -e FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_TASK8_QUALIFICATION_CANDIDATE="${FULLMAG_BENCH_TASK8_QUALIFICATION_CANDIDATE:-.fullmag/reports/task8-qualification/candidate-identity.json}" \
      -e FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR="${FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR:-.fullmag/reports/task8-qualification/mesh-cache}" \
      fem-gpu bash -lc 'cd /workspace && \
        python3 scripts/analysis/fem_gpu_benchmark.py \
        --box500-airbox-interaction-consistency-preset \
        --integrators "$FULLMAG_BENCH_INTEGRATORS" \
        --relax-algorithms "$FULLMAG_BENCH_RELAX_ALGORITHMS" \
        --demag-solvers "$FULLMAG_BENCH_DEMAG_SOLVERS" \
        --demag-preconditioners "$FULLMAG_BENCH_DEMAG_PRECONDITIONERS" \
        --demag-amg-relax-types "$FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES" \
        --demag-amg-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_COARSENINGS" \
        --demag-amg-interpolations "$FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS" \
        --demag-amg-aggressive-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS" \
        --demag-amg-strength-thresholds "$FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS" \
        --demag-amg-max-levels "$FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS" \
        --steps "$FULLMAG_BENCH_STEPS" \
        --repeat "$FULLMAG_BENCH_REPEAT" \
        --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
        --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
        --cpu-gpu-energy-rtol "$FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL" \
        --cpu-gpu-energy-atol "$FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J" \
        --cpu-gpu-torque-rtol "$FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL" \
        --reuse-generated-domain-mesh \
        --generated-domain-mesh-cache-dir "$FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR" \
        --write-task8-qualification-identity "$FULLMAG_BENCH_TASK8_QUALIFICATION_CANDIDATE"'

verify-fem-relaxation-production-benchmark:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DOMAIN_HMAX="${FULLMAG_BENCH_DOMAIN_HMAX:-250e-9}" \
      -e FULLMAG_BENCH_AIRBOX_HMAX="${FULLMAG_BENCH_AIRBOX_HMAX:-500e-9}" \
      -e FULLMAG_BENCH_INTEGRATORS="${FULLMAG_BENCH_INTEGRATORS:-heun}" \
      -e FULLMAG_BENCH_RELAX_ALGORITHMS="${FULLMAG_BENCH_RELAX_ALGORITHMS:-llg_overdamped,projected_gradient_bb,nonlinear_cg}" \
      -e FULLMAG_BENCH_DEMAG_SOLVERS="${FULLMAG_BENCH_DEMAG_SOLVERS:-CG}" \
      -e FULLMAG_BENCH_DEMAG_PRECONDITIONERS="${FULLMAG_BENCH_DEMAG_PRECONDITIONERS:-AMG,JACOBI}" \
      -e FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS="${FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS:-100}" \
      -e FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES="${FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES:-18}" \
      -e FULLMAG_BENCH_DEMAG_AMG_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_COARSENINGS:-8}" \
      -e FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS="${FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS:-6}" \
      -e FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS:-1}" \
      -e FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS="${FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS:-}" \
      -e FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS="${FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS:-}" \
      -e FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC="${FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC:-demag_solver_apply_wall_time_ms}" \
      -e FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS="${FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS:-}" \
      -e FULLMAG_BENCH_STEPS="${FULLMAG_BENCH_STEPS:-32}" \
      -e FULLMAG_BENCH_REPEAT="${FULLMAG_BENCH_REPEAT:-5}" \
      -e FULLMAG_BENCH_THREAD_COUNTS="${FULLMAG_BENCH_THREAD_COUNTS:-1}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-600}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-30}" \
      -e FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP:-3}" \
      -e FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP:-0}" \
      -e FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP:-4}" \
      -e FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP:-3}" \
      -e FULLMAG_BENCH_MIN_SOLVER_NODES="${FULLMAG_BENCH_MIN_SOLVER_NODES:-50}" \
      -e FULLMAG_BENCH_OUTPUT="${FULLMAG_BENCH_OUTPUT:-.fullmag/reports/fullmag_relaxation_production_benchmark.csv}" \
      -e FULLMAG_BENCH_SUMMARY="${FULLMAG_BENCH_SUMMARY:-.fullmag/reports/fullmag_relaxation_production_benchmark_summary.json}" \
      -e FULLMAG_BENCH_TASK8_QUALIFICATION_IDENTITY="${FULLMAG_BENCH_TASK8_QUALIFICATION_IDENTITY:-}" \
      -e FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR="${FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR:-.fullmag/reports/task8-qualification/mesh-cache}" \
      -e FULLMAG_FEM_STEP_PROFILE="${FULLMAG_FEM_STEP_PROFILE:-}" \
      -e FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC="${FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC:-1}" \
      fem-gpu bash -lc 'cd /workspace && \
        demag_budget_args=(); \
        cache_args=(); \
        identity_args=(); \
        if [ -n "$FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS" ]; then demag_budget_args+=(--max-demag-solver-apply-ms "$FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS"); fi; \
        if [ -n "$FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR" ]; then cache_args+=(--generated-domain-mesh-cache-dir "$FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR"); fi; \
        if [ -n "$FULLMAG_BENCH_TASK8_QUALIFICATION_IDENTITY" ]; then identity_args+=(--task8-qualification-identity "$FULLMAG_BENCH_TASK8_QUALIFICATION_IDENTITY"); fi; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
        --box500-airbox-interaction-consistency-preset \
        --integrators "$FULLMAG_BENCH_INTEGRATORS" \
        --relax-algorithms "$FULLMAG_BENCH_RELAX_ALGORITHMS" \
        --demag-solvers "$FULLMAG_BENCH_DEMAG_SOLVERS" \
        --demag-preconditioners "$FULLMAG_BENCH_DEMAG_PRECONDITIONERS" \
        --demag-amg-relax-types "$FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES" \
        --demag-amg-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_COARSENINGS" \
        --demag-amg-interpolations "$FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS" \
        --demag-amg-aggressive-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS" \
        --demag-amg-strength-thresholds "$FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS" \
        --demag-amg-max-levels "$FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS" \
        --demag-convergence-max-iterations "$FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS" \
        --require-demag-setup-reused \
        --require-ncg-accepted-endpoint-reuse \
        --require-demag-single-setup \
        --require-zero-strict-gpu-global-sync \
        --steps "$FULLMAG_BENCH_STEPS" \
        --repeat "$FULLMAG_BENCH_REPEAT" \
        --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
        --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
        --cpu-gpu-energy-rtol "$FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL" \
        --cpu-gpu-energy-atol "$FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J" \
        --cpu-gpu-torque-rtol "$FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL" \
        --output "$FULLMAG_BENCH_OUTPUT" \
        --cpu-gpu-summary-output "$FULLMAG_BENCH_SUMMARY" \
        "${identity_args[@]}" \
        --quiet-json-summary \
        --reuse-generated-domain-mesh \
        "${cache_args[@]}" \
        --require-adaptive-gpu-rk-acceptance \
        --emit-best-demag-policy \
        --best-demag-policy-metric "$FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC" \
        --require-best-demag-policy \
        --require-gpu-control-readback-budget \
        --require-gpu-phase-timings \
        --gpu-control-readback-per-step "$FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP" \
        --gpu-llg-control-readback-per-step "$FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP" \
        --gpu-pgbb-control-readback-per-step "$FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP" \
        --gpu-ncg-control-readback-per-step "$FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP" \
        --require-min-solver-nodes "$FULLMAG_BENCH_MIN_SOLVER_NODES" \
        --require-demag-converged \
        --require-cpu-gpu-consistency \
        --require-gpu-strict-residency \
        "${demag_budget_args[@]}"'
    # FEM-TD-PHY-STT-001: keep the production benchmark extended with the
    # versioned Zhang-Li CPU/GPU skew-tetra gate.  Its validator owns the STT
    # oracle and provenance; the relaxation benchmark above remains unchanged.
    just verify-fem-zhang-li-skew-tetra-runtime

calibrate-fem-relaxation-torque-default:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports/fem-relaxation-torque-calibration/mesh-cache
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_CALIBRATION_STEP_BUDGETS="${FULLMAG_CALIBRATION_STEP_BUDGETS:-128 256 512}" \
      -e FULLMAG_CALIBRATION_INTEGRATORS="${FULLMAG_CALIBRATION_INTEGRATORS:-rk23,rk45}" \
      -e FULLMAG_CALIBRATION_SCENARIOS="${FULLMAG_CALIBRATION_SCENARIOS:-relax_exchange_only,relax_exchange_demag}" \
      -e FULLMAG_CALIBRATION_TIMESTEP_POLICIES="${FULLMAG_CALIBRATION_TIMESTEP_POLICIES:-fixed,adaptive}" \
      -e FULLMAG_CALIBRATION_BACKENDS="${FULLMAG_CALIBRATION_BACKENDS:-cpu,gpu}" \
      -e FULLMAG_CALIBRATION_THREAD_COUNTS="${FULLMAG_CALIBRATION_THREAD_COUNTS:-4}" \
      -e FULLMAG_CALIBRATION_DT_S="${FULLMAG_CALIBRATION_DT_S:-1e-14}" \
      -e FULLMAG_CALIBRATION_RESOLUTIONS="${FULLMAG_CALIBRATION_RESOLUTIONS:-coarse:20e-9:100e-9 fine:10e-9:50e-9}" \
      -e FULLMAG_CALIBRATION_CASE_TIMEOUT_S="${FULLMAG_CALIBRATION_CASE_TIMEOUT_S:-900}" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        report_dir=.fullmag/reports/fem-relaxation-torque-calibration; \
        calibration_inputs=""; \
        for resolution in $FULLMAG_CALIBRATION_RESOLUTIONS; do \
          IFS=: read -r label domain_hmax airbox_hmax <<< "$resolution"; \
          for steps in $FULLMAG_CALIBRATION_STEP_BUDGETS; do \
            FULLMAG_BENCH_DOMAIN_HMAX="$domain_hmax" \
            FULLMAG_BENCH_AIRBOX_HMAX="$airbox_hmax" \
            python3 scripts/analysis/fem_gpu_benchmark.py \
              --meshes examples/assets/bench_box_200x50x10nm.mesh.json,examples/assets/bench_box_fine.mesh.json \
              --scenarios "$FULLMAG_CALIBRATION_SCENARIOS" \
              --integrators "$FULLMAG_CALIBRATION_INTEGRATORS" \
              --relax-algorithms llg_overdamped \
              --timestep-policies "$FULLMAG_CALIBRATION_TIMESTEP_POLICIES" \
              --backends "$FULLMAG_CALIBRATION_BACKENDS" \
              --thread-counts "$FULLMAG_CALIBRATION_THREAD_COUNTS" \
              --steps "$steps" \
              --dt "$FULLMAG_CALIBRATION_DT_S" \
              --relax-torque-tolerance-apm 1e-12 \
              --case-timeout-s "$FULLMAG_CALIBRATION_CASE_TIMEOUT_S" \
              --output "$report_dir/raw-${label}-${steps}.csv" \
              --cpu-gpu-summary-output "$report_dir/raw-${label}-${steps}.summary.json" \
              --generated-domain-mesh-cache-dir "$report_dir/mesh-cache" \
              --reuse-generated-domain-mesh \
              --require-stable-solver-mesh \
              --require-demag-converged \
              --require-cpu-gpu-consistency \
              --quiet-json-summary; \
            calibration_inputs="$calibration_inputs $report_dir/raw-${label}-${steps}.csv"; \
          done; \
        done; \
        python3 scripts/analysis/calibrate_fem_relaxation_torque_default.py \
          $calibration_inputs \
          --summary "$report_dir/calibration_summary.json" \
          --plot "$report_dir/final_torque_vs_step_budget.png"'

# Task 6: the v2 calibration is a full algorithm/physics/mesh/backend matrix.
# The runtime is mounted explicitly so the CSV provenance cannot silently use
# a host binary or a stale container copy. A partial scope is diagnostic only
# and is never allowed to promote a default.
calibrate-fem-relaxation-torque-default-v2:
    just ensure-managed-fem-runtime
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
    test -x "$runtime_root/bin/fullmag-fem-gpu"; \
    test -f "$runtime_root/manifest.json"; \
    report_dir=.fullmag/reports/fem-relaxation-torque-calibration-v2; \
    mkdir -p "$report_dir/mesh-cache"; \
    docker compose --profile fem-gpu run --rm -T \
      -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
      -e FULLMAG_BENCH_GPU_BIN=/workspace/.fullmag/runtime/bin/fullmag-fem-gpu \
      -e FULLMAG_BENCH_CPU_BIN=/workspace/.fullmag/runtime/bin/fullmag-fem-gpu \
      -e FULLMAG_TORQUE_CALIBRATION_SCOPE="${FULLMAG_TORQUE_CALIBRATION_SCOPE:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_REPEAT="${FULLMAG_TORQUE_CALIBRATION_REPEAT:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_MESHES="${FULLMAG_TORQUE_CALIBRATION_MESHES:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_SCENARIOS="${FULLMAG_TORQUE_CALIBRATION_SCENARIOS:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_STEP_BUDGETS="${FULLMAG_TORQUE_CALIBRATION_STEP_BUDGETS:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_THREAD_COUNTS="${FULLMAG_TORQUE_CALIBRATION_THREAD_COUNTS:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_DT_S="${FULLMAG_TORQUE_CALIBRATION_DT_S:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_TOLERANCE_APM="${FULLMAG_TORQUE_CALIBRATION_TOLERANCE_APM:-}" \
      -e FULLMAG_TORQUE_CALIBRATION_CASE_TIMEOUT_S="${FULLMAG_TORQUE_CALIBRATION_CASE_TIMEOUT_S:-}" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        report_dir=.fullmag/reports/fem-relaxation-torque-calibration-v2; \
        scope="$FULLMAG_TORQUE_CALIBRATION_SCOPE"; \
        repeat_count="$FULLMAG_TORQUE_CALIBRATION_REPEAT"; \
        meshes="$FULLMAG_TORQUE_CALIBRATION_MESHES"; \
        scenarios="$FULLMAG_TORQUE_CALIBRATION_SCENARIOS"; \
        steps_list="$FULLMAG_TORQUE_CALIBRATION_STEP_BUDGETS"; \
        thread_counts="$FULLMAG_TORQUE_CALIBRATION_THREAD_COUNTS"; \
        dt_s="$FULLMAG_TORQUE_CALIBRATION_DT_S"; \
        tolerance_apm="$FULLMAG_TORQUE_CALIBRATION_TOLERANCE_APM"; \
        timeout_s="$FULLMAG_TORQUE_CALIBRATION_CASE_TIMEOUT_S"; \
        [ -n "$scope" ] || scope=full; \
        [ -n "$repeat_count" ] || repeat_count=3; \
        [ -n "$meshes" ] || meshes=coarse,medium,fine; \
        [ -n "$scenarios" ] || scenarios=box500_airbox_exchange_only,box500_airbox_exchange_demag,box500_airbox_exchange_demag_anis_uniaxial,box500_airbox_exchange_demag_multidomain; \
        [ -n "$steps_list" ] || steps_list="128 256 512"; \
        [ -n "$thread_counts" ] || thread_counts=auto; \
        [ -n "$dt_s" ] || dt_s=1e-14; \
        [ -n "$tolerance_apm" ] || tolerance_apm=1e-12; \
        [ -n "$timeout_s" ] || timeout_s=900; \
        scope_args=""; \
        if [ "$scope" != full ]; then scope_args="--allow-incomplete-matrix"; fi; \
        calibration_inputs=""; \
        for steps in $steps_list; do \
          python3 scripts/analysis/fem_gpu_benchmark.py \
            --meshes "$meshes" \
            --scenarios "$scenarios" \
            --integrators rk23,rk45 \
            --relax-algorithms projected_gradient_bb,nonlinear_cg,llg_overdamped \
            --timestep-policies fixed,adaptive \
            --backends cpu,gpu \
            --thread-counts "$thread_counts" \
            --steps "$steps" \
            --repeat "$repeat_count" \
            --dt "$dt_s" \
            --relax-torque-tolerance-apm "$tolerance_apm" \
            --case-timeout-s "$timeout_s" \
            --output "$report_dir/raw-$steps.csv" \
            --relaxation-torque-calibration-suite examples/assets/fem_performance/relaxation_torque_calibration_suite_v2.json \
            --generated-domain-mesh-cache-dir "$report_dir/mesh-cache" \
            --reuse-generated-domain-mesh \
            --require-stable-solver-mesh \
            --capture-final-magnetization \
            --require-demag-converged; \
          calibration_inputs="$calibration_inputs $report_dir/raw-$steps.csv"; \
        done; \
        python3 scripts/analysis/calibrate_fem_relaxation_torque_default.py \
          $calibration_inputs \
          --suite examples/assets/fem_performance/relaxation_torque_calibration_suite_v2.json \
          --summary "$report_dir/calibration_summary.json" \
          --plot "$report_dir/final_torque_vs_step_budget.png" \
          $scope_args; \
        cp /workspace/.fullmag/runtime/manifest.json "$report_dir/runtime-manifest.json"'

generate-fem-gpu-performance-fixtures:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_GMSH_THREADS=1 \
      fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/fem_gpu_benchmark.py \
        --meshes coarse \
        --scenarios box500_airbox_exchange_demag \
        --relax-algorithms nonlinear_cg \
        --steps 1 \
        --reuse-generated-domain-mesh \
        --generated-domain-mesh-cache-dir examples/assets/fem_performance \
        --write-fixture-manifest examples/assets/fem_performance/box500_airbox_exchange_demag_v1.fixture.json \
        --write-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json'

# Task 1 writes only meshes exported from the canonical execution-plan metadata.
# The recipe is intentionally separate from the historical v1 generator until
# the managed runtime can be regenerated and the strict builder gate passes.
generate-fem-performance-fixture-v2:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
      test -x "$runtime_root/bin/fullmag-fem-gpu"; \
      test -f "$runtime_root/manifest.json"; \
      COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
      -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_GMSH_THREADS=1 \
      fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/fem_gpu_benchmark.py \
        --meshes coarse \
        --scenarios box500_airbox_exchange_demag \
        --relax-algorithms nonlinear_cg \
        --demag-rtols 1e-12 \
        --demag-amg-relax-types 6 \
        --steps 1 \
        --reuse-generated-domain-mesh \
        --generated-domain-mesh-cache-dir examples/assets/fem_performance \
        --write-fixture-manifest examples/assets/fem_performance/box500_airbox_exchange_demag_v2.fixture.json \
        --write-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v2.json'

verify-fem-performance-fixture-v2:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    test -f examples/assets/fem_performance/box500_airbox_exchange_demag_v2.fixture.json
    test -f examples/assets/fem_performance/amg_qualification_suite_v2.json
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
      test -x "$runtime_root/bin/fullmag-fem-gpu" && test -f "$runtime_root/manifest.json"; \
      target_slug="$(basename "$PWD" | sed 's/[^A-Za-z0-9._-]/-/g')"; \
      target_digest="$(printf '%s' "$PWD" | sha256sum | cut -c1-64)"; \
      target_dir="/mnt/fullmag-zfn2-native/managed-fem-runtime/${target_slug}-${target_digest}"; \
      test -d "$target_dir" && test -w "$target_dir"; \
      COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
        -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
        -v "$target_dir:/workspace/target" \
        -e PYTHONPATH=/workspace/packages/fullmag-py/src \
        -e FULLMAG_PYTHON=/usr/bin/python3 \
        -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
        -e FULLMAG_FEM_EXECUTION=cpu \
        fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
          build_dir=/workspace/target/task1-performance-fixture-v2/native; \
          cmake -S native -B "$build_dir" -DCMAKE_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=ON -DFULLMAG_USE_MFEM_STACK=ON -DFULLMAG_FEM_WITH_SLEPC=ON; \
          cmake --build "$build_dir" --target fem_mixed_p1_contract; \
          LD_LIBRARY_PATH="$build_dir/backends/fem:${LD_LIBRARY_PATH:-}" FULLMAG_MIXED_P1_ROLLBACK_DEVICE=cpu "$build_dir/backends/fem/fem_mixed_p1_contract"; \
          report_dir=.fullmag/reports/fem-performance-fixture-v2; mkdir -p "$report_dir"; \
          while IFS=$'\''\t'\'' read -r resolution solver_mesh domain_hmax airbox_hmax solver_mesh_signature problem_ir_sha256; do \
            FULLMAG_BENCH_DOMAIN_MESH="$solver_mesh" FULLMAG_BENCH_DOMAIN_HMAX="$domain_hmax" FULLMAG_BENCH_AIRBOX_HMAX="$airbox_hmax" \
              python3 scripts/analysis/fem_gpu_benchmark.py \
                --meshes coarse --scenarios box500_airbox_exchange_demag \
                --integrators heun --relax-algorithms nonlinear_cg --backends cpu \
                --demag-solvers CG --demag-preconditioners AMG --demag-rtols 1e-12 \
                --demag-amg-relax-types 6 --steps 1 --repeat 1 \
                --expected-solver-mesh-signature "$solver_mesh_signature" \
                --output "$report_dir/$resolution.csv" --quiet-json-summary; \
          done < <(python3 scripts/analysis/fem_gpu_benchmark.py --list-amg-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v2.json)'

verify-fem-gpu-performance-regression:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DOMAIN_HMAX=50e-9 \
      -e FULLMAG_BENCH_AIRBOX_HMAX=100e-9 \
      -e FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP:-3}" \
      -e FULLMAG_BENCH_REPEAT="${FULLMAG_BENCH_REPEAT:-5}" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        python3 -c '"'"'import csv,json,subprocess; from pathlib import Path; environment=json.loads(Path("benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json").read_text()); row=next(csv.reader([subprocess.check_output(["nvidia-smi", "--query-gpu=uuid,name,compute_cap", "--format=csv,noheader"], text=True).splitlines()[0]], skipinitialspace=True)); actual={"uuid": row[0].strip(), "name": row[1].strip(), "compute_capability": row[2].strip()}; expected=environment["gpu"]; mismatches=[key for key in ("uuid", "name", "compute_capability") if str(actual[key]) != str(expected[key])]; assert not mismatches, f"GPU identity differs from accepted baseline: {mismatches}; expected={expected}; actual={actual}"'"'"'; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes coarse \
          --scenarios box500_airbox_exchange_demag \
          --integrators heun \
          --relax-algorithms nonlinear_cg \
          --demag-preconditioners AMG \
          --demag-amg-relax-types 6 \
          --steps 64 \
          --fixture-manifest examples/assets/fem_performance/box500_airbox_exchange_demag_v1.fixture.json \
          --fixture-environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
          --require-fixture-identity \
          --gpu-warmup \
          --repeat "$FULLMAG_BENCH_REPEAT" \
          --reuse-generated-domain-mesh \
          --require-stable-solver-mesh \
          --accepted-baseline benchmarks/fem-gpu/accepted/rtx4080-sm89/benchmark.csv \
          --require-accepted-baseline \
          --max-performance-regression-percent 5 \
          --require-demag-converged \
          --require-cpu-gpu-consistency \
          --require-gpu-strict-residency \
          --require-gpu-control-readback-budget \
          --gpu-ncg-control-readback-per-step "$FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP" \
          --output .fullmag/reports/fem_gpu_performance_regression.csv \
          --cpu-gpu-summary-output .fullmag/reports/fem_gpu_performance_regression_summary.json'

verify-fem-gpu-relaxation-preconditioner-qualification:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FEM_STEP_PROFILE=1 \
      -e FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC=1 \
      -e FULLMAG_GMSH_THREADS=1 \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes coarse,medium,fine \
          --scenarios box500_airbox_exchange_demag \
          --integrators heun \
          --backends cpu,gpu \
          --timestep-policies fixed \
          --thread-counts 1 \
          --relax-algorithms nonlinear_cg \
          --relaxation-preconditioner-strategies none \
          --demag-solvers CG \
          --demag-preconditioners AMG \
          --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 \
          --steps 64 \
          --dt 1e-13 \
          --relax-torque-tolerance-apm 8000 \
          --repeat 1 \
          --case-timeout-s 900 \
          --gpu-warmup \
          --reuse-generated-domain-mesh \
          --require-stable-solver-mesh \
          --require-demag-converged \
          --require-gpu-strict-residency \
          --require-gpu-control-readback-budget \
          --capture-final-magnetization \
          --task11-relaxation-preconditioner-cpu-gpu-parity-sweep \
          --task11-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json \
          --task11-qualification-environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
          --output .fullmag/reports/task-11-relaxation-preconditioner-cpu-gpu-parity.csv \
          --quiet-json-summary; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes coarse,medium,fine \
          --scenarios box500_airbox_exchange_demag \
          --integrators heun \
          --backends gpu \
          --timestep-policies fixed \
          --thread-counts 1 \
          --relax-algorithms nonlinear_cg \
          --relaxation-preconditioner-strategies none,diagonal_mass,lumped_exchange_mass_cg4,lumped_exchange_mass_cg8,stagnation_triggered_cg8 \
          --demag-solvers CG \
          --demag-preconditioners AMG \
          --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 \
          --steps 64 \
          --dt 1e-13 \
          --relax-torque-tolerance-apm 8000 \
          --repeat 5 \
          --case-timeout-s 900 \
          --gpu-warmup \
          --reuse-generated-domain-mesh \
          --require-stable-solver-mesh \
          --require-demag-converged \
          --require-gpu-strict-residency \
          --require-gpu-control-readback-budget \
          --task11-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json \
          --task11-qualification-environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
          --output .fullmag/reports/task-11-relaxation-preconditioner.csv \
          --quiet-json-summary; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --relaxation-preconditioner-qualification-input .fullmag/reports/task-11-relaxation-preconditioner.csv \
          --relaxation-preconditioner-cpu-gpu-parity-input .fullmag/reports/task-11-relaxation-preconditioner-cpu-gpu-parity.csv \
          --task11-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json \
          --task11-qualification-environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
          --relaxation-preconditioner-qualification-output .fullmag/reports/task-11-relaxation-preconditioner-qualification.json'

verify-fem-gpu-host-thread-policy-qualification:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports/task-12-host-thread-policy/mesh-cache
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC=1 \
      -e FULLMAG_GMSH_THREADS=1 \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        FULLMAG_BENCH_THREAD_COUNTS="1,2,4,8"; \
        FULLMAG_BENCH_REPEAT="5"; \
        FULLMAG_FEM_STEP_PROFILE=0 python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes fine --scenarios box500_airbox_exchange_demag \
          --integrators heun --backends gpu --timestep-policies fixed \
          --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
          --relax-algorithms projected_gradient_bb \
          --demag-solvers CG --demag-preconditioners AMG --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 --steps 32 --repeat "$FULLMAG_BENCH_REPEAT" \
          --gpu-warmup --reuse-generated-domain-mesh \
          --gpu-host-thread-qualification-run \
          --generated-domain-mesh-cache-dir .fullmag/reports/task-12-host-thread-policy/mesh-cache \
          --require-stable-solver-mesh --require-demag-converged \
          --require-gpu-strict-residency --require-gpu-control-readback-budget \
          --ui-surface headless \
          --output .fullmag/reports/task-12-host-thread-policy/headless-profiler-off.csv \
          --quiet-json-summary; \
        FULLMAG_FEM_STEP_PROFILE=1 python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes fine --scenarios box500_airbox_exchange_demag \
          --integrators heun --backends gpu --timestep-policies fixed \
          --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
          --relax-algorithms projected_gradient_bb \
          --demag-solvers CG --demag-preconditioners AMG --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 --steps 32 --repeat "$FULLMAG_BENCH_REPEAT" \
          --gpu-warmup --reuse-generated-domain-mesh \
          --gpu-host-thread-qualification-run \
          --generated-domain-mesh-cache-dir .fullmag/reports/task-12-host-thread-policy/mesh-cache \
          --require-stable-solver-mesh --require-demag-converged \
          --require-gpu-strict-residency --require-gpu-control-readback-budget \
          --ui-surface headless \
          --output .fullmag/reports/task-12-host-thread-policy/headless-profiler-on.csv \
          --quiet-json-summary; \
        FULLMAG_FEM_STEP_PROFILE=0 python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes fine --scenarios box500_airbox_exchange_demag \
          --integrators heun --backends gpu --timestep-policies fixed \
          --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
          --relax-algorithms projected_gradient_bb \
          --demag-solvers CG --demag-preconditioners AMG --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 --steps 32 --repeat "$FULLMAG_BENCH_REPEAT" \
          --gpu-warmup --reuse-generated-domain-mesh \
          --gpu-host-thread-qualification-run \
          --generated-domain-mesh-cache-dir .fullmag/reports/task-12-host-thread-policy/mesh-cache \
          --require-stable-solver-mesh --require-demag-converged \
          --require-gpu-strict-residency --require-gpu-control-readback-budget \
          --ui-surface interactive \
          --output .fullmag/reports/task-12-host-thread-policy/interactive-profiler-off.csv \
          --quiet-json-summary; \
        FULLMAG_FEM_STEP_PROFILE=1 python3 scripts/analysis/fem_gpu_benchmark.py \
          --meshes fine --scenarios box500_airbox_exchange_demag \
          --integrators heun --backends gpu --timestep-policies fixed \
          --thread-counts "$FULLMAG_BENCH_THREAD_COUNTS" \
          --relax-algorithms projected_gradient_bb \
          --demag-solvers CG --demag-preconditioners AMG --demag-rtols 1e-12 \
          --demag-amg-relax-types 6 --steps 32 --repeat "$FULLMAG_BENCH_REPEAT" \
          --gpu-warmup --reuse-generated-domain-mesh \
          --gpu-host-thread-qualification-run \
          --generated-domain-mesh-cache-dir .fullmag/reports/task-12-host-thread-policy/mesh-cache \
          --require-stable-solver-mesh --require-demag-converged \
          --require-gpu-strict-residency --require-gpu-control-readback-budget \
          --ui-surface interactive \
          --output .fullmag/reports/task-12-host-thread-policy/interactive-profiler-on.csv \
          --quiet-json-summary; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --gpu-host-thread-qualification-inputs \
            .fullmag/reports/task-12-host-thread-policy/headless-profiler-off.csv,.fullmag/reports/task-12-host-thread-policy/headless-profiler-on.csv,.fullmag/reports/task-12-host-thread-policy/interactive-profiler-off.csv,.fullmag/reports/task-12-host-thread-policy/interactive-profiler-on.csv \
          --gpu-host-thread-qualification-output \
            .fullmag/reports/task-12-host-thread-policy/qualification.json'

capture-fem-gpu-pre-remediation-performance-baseline:
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports
    COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DOMAIN_HMAX=50e-9 \
      -e FULLMAG_BENCH_AIRBOX_HMAX=100e-9 \
      fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/fem_gpu_benchmark.py \
        --meshes coarse \
        --scenarios box500_airbox_exchange_demag \
        --integrators heun \
        --relax-algorithms nonlinear_cg \
        --demag-preconditioners AMG \
        --demag-amg-relax-types 6 \
        --steps 64 \
        --repeat 5 \
        --fixture-manifest examples/assets/fem_performance/box500_airbox_exchange_demag_v1.fixture.json \
        --fixture-environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
        --require-fixture-identity \
        --gpu-warmup \
        --reuse-generated-domain-mesh \
        --require-stable-solver-mesh \
        --require-demag-converged \
        --require-cpu-gpu-consistency \
        --require-gpu-strict-residency \
        --output .fullmag/reports/fullmag_fem_gpu_pre_remediation_performance_baseline.csv \
        --cpu-gpu-summary-output .fullmag/reports/fullmag_fem_gpu_pre_remediation_performance_baseline_summary.json'

verify-fem-gpu-pre-remediation-runtime-restore:
    state_file="$(mktemp ${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/fem-gpu-restore-state.XXXXXX.json)"; \
      trap 'rm -f -- "$state_file"' EXIT; \
      python3 scripts/verify_fem_gpu_runtime_restore.py capture \
        --environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
        --state "$state_file"; \
      COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" just rebuild-fem-runtime; \
      python3 scripts/verify_fem_gpu_runtime_restore.py compare \
        --environment benchmarks/fem-gpu/accepted/rtx4080-sm89/environment.json \
        --state "$state_file"

verify-fem-gpu-demag-performance-benchmark:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DOMAIN_HMAX="${FULLMAG_BENCH_DOMAIN_HMAX:-50e-9}" \
      -e FULLMAG_BENCH_AIRBOX_HMAX="${FULLMAG_BENCH_AIRBOX_HMAX:-100e-9}" \
      -e FULLMAG_BENCH_MESHES="${FULLMAG_BENCH_MESHES:-coarse}" \
      -e FULLMAG_BENCH_SCENARIOS="${FULLMAG_BENCH_SCENARIOS:-box500_airbox_exchange_demag,box500_airbox_exchange_demag_anis_uniaxial,box500_airbox_exchange_demag_anis_cubic}" \
      -e FULLMAG_BENCH_INTEGRATORS="${FULLMAG_BENCH_INTEGRATORS:-heun}" \
      -e FULLMAG_BENCH_RELAX_ALGORITHMS="${FULLMAG_BENCH_RELAX_ALGORITHMS:-llg_overdamped,projected_gradient_bb,nonlinear_cg}" \
      -e FULLMAG_BENCH_DEMAG_SOLVERS="${FULLMAG_BENCH_DEMAG_SOLVERS:-CG}" \
      -e FULLMAG_BENCH_DEMAG_PRECONDITIONERS="${FULLMAG_BENCH_DEMAG_PRECONDITIONERS:-OMIT,AMG,JACOBI}" \
      -e FULLMAG_BENCH_DEMAG_RTOLS="${FULLMAG_BENCH_DEMAG_RTOLS:-1e-8}" \
      -e FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS="${FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS:-100}" \
      -e FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES="${FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES:-18}" \
      -e FULLMAG_BENCH_DEMAG_AMG_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_COARSENINGS:-8}" \
      -e FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS="${FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS:-6}" \
      -e FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS="${FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS:-1}" \
      -e FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS="${FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS:-}" \
      -e FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS="${FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS:-}" \
      -e FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC="${FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC:-demag_solver_apply_wall_time_ms}" \
      -e FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS="${FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS:-5000}" \
      -e FULLMAG_BENCH_STEPS="${FULLMAG_BENCH_STEPS:-4}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-900}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-30}" \
      -e FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-1e-6}" \
      -e FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP:-4}" \
      -e FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP:-0}" \
      -e FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP:-4}" \
      -e FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP="${FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP:-3}" \
      -e FULLMAG_BENCH_MIN_SOLVER_NODES="${FULLMAG_BENCH_MIN_SOLVER_NODES:-800}" \
      -e FULLMAG_BENCH_MIN_GPU_DEMAG_TOTAL_SPEEDUP="${FULLMAG_BENCH_MIN_GPU_DEMAG_TOTAL_SPEEDUP:-2}" \
      -e FULLMAG_BENCH_ACCEPTED_BASELINE="${FULLMAG_BENCH_ACCEPTED_BASELINE:-}" \
      -e FULLMAG_BENCH_REQUIRE_ACCEPTED_BASELINE="${FULLMAG_BENCH_REQUIRE_ACCEPTED_BASELINE:-0}" \
      -e FULLMAG_BENCH_MAX_PERFORMANCE_REGRESSION_PERCENT="${FULLMAG_BENCH_MAX_PERFORMANCE_REGRESSION_PERCENT:-10}" \
      -e FULLMAG_BENCH_OUTPUT="${FULLMAG_BENCH_OUTPUT:-.fullmag/reports/fullmag_fem_gpu_demag_performance_benchmark.csv}" \
      -e FULLMAG_BENCH_SUMMARY="${FULLMAG_BENCH_SUMMARY:-.fullmag/reports/fullmag_fem_gpu_demag_performance_benchmark_summary.json}" \
      -e FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR="${FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR:-}" \
      -e FULLMAG_FEM_STEP_PROFILE="${FULLMAG_FEM_STEP_PROFILE:-1}" \
      -e FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC="${FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC:-1}" \
      fem-gpu bash -lc 'cd /workspace && \
        baseline_args=(); \
        demag_budget_args=(); \
        cache_args=(); \
        if [ -n "$FULLMAG_BENCH_ACCEPTED_BASELINE" ]; then baseline_args+=(--accepted-baseline "$FULLMAG_BENCH_ACCEPTED_BASELINE"); fi; \
        if [ "$FULLMAG_BENCH_REQUIRE_ACCEPTED_BASELINE" = "1" ]; then baseline_args+=(--require-accepted-baseline); fi; \
        if [ -n "$FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS" ]; then demag_budget_args+=(--max-demag-solver-apply-ms "$FULLMAG_BENCH_MAX_DEMAG_SOLVER_APPLY_MS"); fi; \
        if [ -n "$FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR" ]; then cache_args+=(--generated-domain-mesh-cache-dir "$FULLMAG_BENCH_DOMAIN_MESH_CACHE_DIR"); fi; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
        --meshes "$FULLMAG_BENCH_MESHES" \
        --scenarios "$FULLMAG_BENCH_SCENARIOS" \
        --integrators "$FULLMAG_BENCH_INTEGRATORS" \
        --relax-algorithms "$FULLMAG_BENCH_RELAX_ALGORITHMS" \
        --demag-solvers "$FULLMAG_BENCH_DEMAG_SOLVERS" \
        --demag-preconditioners "$FULLMAG_BENCH_DEMAG_PRECONDITIONERS" \
        --demag-rtols "$FULLMAG_BENCH_DEMAG_RTOLS" \
        --demag-amg-relax-types "$FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES" \
        --demag-amg-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_COARSENINGS" \
        --demag-amg-interpolations "$FULLMAG_BENCH_DEMAG_AMG_INTERPOLATIONS" \
        --demag-amg-aggressive-coarsenings "$FULLMAG_BENCH_DEMAG_AMG_AGGRESSIVE_COARSENINGS" \
        --demag-amg-strength-thresholds "$FULLMAG_BENCH_DEMAG_AMG_STRENGTH_THRESHOLDS" \
        --demag-amg-max-levels "$FULLMAG_BENCH_DEMAG_AMG_MAX_LEVELS" \
        --demag-convergence-max-iterations "$FULLMAG_BENCH_DEMAG_CONVERGENCE_MAX_ITERATIONS" \
        --require-demag-setup-reused \
        --require-ncg-accepted-endpoint-reuse \
        --require-demag-single-setup \
        --require-zero-strict-gpu-global-sync \
        --steps "$FULLMAG_BENCH_STEPS" \
        --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
        --cpu-gpu-energy-rtol "$FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL" \
        --cpu-gpu-energy-atol "$FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J" \
        --cpu-gpu-torque-rtol "$FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL" \
        --output "$FULLMAG_BENCH_OUTPUT" \
        --cpu-gpu-summary-output "$FULLMAG_BENCH_SUMMARY" \
        --quiet-json-summary \
        --gpu-warmup \
        --reuse-generated-domain-mesh \
        "${cache_args[@]}" \
        --require-adaptive-gpu-rk-acceptance \
        --emit-best-demag-policy \
        --best-demag-policy-metric "$FULLMAG_BENCH_BEST_DEMAG_POLICY_METRIC" \
        --require-best-demag-policy \
        --require-gpu-control-readback-budget \
        --require-gpu-phase-timings \
        --gpu-control-readback-per-step "$FULLMAG_BENCH_GPU_CONTROL_READBACK_PER_STEP" \
        --gpu-llg-control-readback-per-step "$FULLMAG_BENCH_GPU_LLG_CONTROL_READBACK_PER_STEP" \
        --gpu-pgbb-control-readback-per-step "$FULLMAG_BENCH_GPU_PGBB_CONTROL_READBACK_PER_STEP" \
        --gpu-ncg-control-readback-per-step "$FULLMAG_BENCH_GPU_NCG_CONTROL_READBACK_PER_STEP" \
        --require-min-solver-nodes "$FULLMAG_BENCH_MIN_SOLVER_NODES" \
        --min-gpu-demag-total-speedup "$FULLMAG_BENCH_MIN_GPU_DEMAG_TOTAL_SPEEDUP" \
        --require-demag-converged \
        --require-cpu-gpu-consistency \
        --require-gpu-strict-residency \
        --max-performance-regression-percent "$FULLMAG_BENCH_MAX_PERFORMANCE_REGRESSION_PERCENT" \
        "${baseline_args[@]}" \
        "${demag_budget_args[@]}"'

# T12: prove that profiled FEM GPU HYPRE solves publish separate host/device
# timing, while the disabled profiler publishes no timing events. This is a
# diagnostic gate, not a performance claim; both profiler states use the same
# coarse/fine workload and exact demag policy.
verify-fem-hypre-device-timing:
    just ensure-managed-fem-runtime
    mkdir -p .fullmag/reports/task-12-hypre-device-timing
    runtime_root="$(readlink -f .fullmag/runtimes/fem-gpu-host)"; \
      test -x "$runtime_root/bin/fullmag-fem-gpu"; \
      test -f "$runtime_root/manifest.json"; \
      COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm \
      -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
      -e FULLMAG_BENCH_GPU_BIN=/workspace/.fullmag/runtime/bin/fullmag-fem-gpu \
      -e FULLMAG_FEM_ASSERT_NO_HOT_LOOP_COMPUTE_SYNC=1 \
      -e FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE="${FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE:-8000.0}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-900}" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        report_dir=.fullmag/reports/task-12-hypre-device-timing; \
        for profiler in off on; do \
          if [ "$profiler" = on ]; then profile=1; profile_args=(--require-gpu-phase-timings); else profile=0; profile_args=(); fi; \
          FULLMAG_FEM_STEP_PROFILE="$profile" python3 scripts/analysis/fem_gpu_benchmark.py \
            --meshes coarse,fine \
            --scenarios box500_airbox_exchange_demag \
            --integrators heun \
            --backends gpu \
            --timestep-policies fixed \
            --relax-algorithms nonlinear_cg \
            --demag-solvers CG \
            --demag-preconditioners AMG \
            --demag-rtols 1e-12 \
            --demag-amg-relax-types 6 \
            --demag-amg-coarsenings 8 \
            --demag-amg-interpolations 6 \
            --demag-amg-aggressive-coarsenings 1 \
            --steps 2 \
            --dt 1e-13 \
            --repeat 1 \
            --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
            --gpu-warmup \
            --relaxation-torque-calibration-suite examples/assets/fem_performance/relaxation_torque_calibration_suite_v2.json \
            --require-demag-converged \
            --require-zero-strict-gpu-global-sync \
            --require-gpu-strict-residency \
            --output "$report_dir/profiler-$profiler.csv" \
            --quiet-json-summary \
            "${profile_args[@]}"; \
        done; \
        python3 scripts/validate_fem_hypre_device_timing.py \
          --input "$report_dir/profiler-off.csv" "$report_dir/profiler-on.csv" \
          --output "$report_dir/summary.json"'

bench-fem-gpu-demag-amg-profile-sweep:
    just ensure-managed-fem-runtime
    just verify-fem-demag-poisson-contract
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES="${FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES:-18,6}" \
      -e FULLMAG_BENCH_RELAX_ALGORITHMS="${FULLMAG_BENCH_RELAX_ALGORITHMS:-projected_gradient_bb,nonlinear_cg}" \
      -e FULLMAG_BENCH_REPEAT="${FULLMAG_BENCH_REPEAT:-5}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-300}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        report_dir=.fullmag/reports/fem-amg-relax-policy-qualification; \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" "$report_dir" 2>/dev/null || true'\'' EXIT; \
        rm -rf "$report_dir"; mkdir -p "$report_dir"; \
        input_csvs=(); \
        while IFS=$'\''\t'\'' read -r resolution solver_mesh domain_hmax airbox_hmax solver_mesh_signature problem_ir_sha256; do \
          for profiler in off on; do \
            if [ "$profiler" = on ]; then export FULLMAG_FEM_STEP_PROFILE=1; profile_args=(--require-gpu-phase-timings); else export FULLMAG_FEM_STEP_PROFILE=0; profile_args=(); fi; \
            export FULLMAG_BENCH_DOMAIN_MESH="$solver_mesh" FULLMAG_BENCH_DOMAIN_HMAX="$domain_hmax" FULLMAG_BENCH_AIRBOX_HMAX="$airbox_hmax"; \
            stem="$report_dir/${resolution}-profiler-${profiler}"; \
            benchmark_args=( \
              --meshes coarse \
              --scenarios box500_airbox_exchange_demag \
              --integrators heun \
              --backends fem_cpu,fem_gpu \
              --timestep-policies fixed \
        --relax-algorithms "$FULLMAG_BENCH_RELAX_ALGORITHMS" \
              --demag-solvers CG \
              --demag-preconditioners AMG \
              --demag-rtols 1e-12 \
        --demag-amg-relax-types "$FULLMAG_BENCH_DEMAG_AMG_RELAX_TYPES" \
              --demag-amg-coarsenings 8 \
              --demag-amg-interpolations 6 \
              --demag-amg-aggressive-coarsenings 1 \
              --steps 64 \
              --relax-torque-tolerance-t 1e-4 \
              --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
              --expected-solver-mesh-signature "$solver_mesh_signature" \
              --qualification-fixture-problem-ir-sha256 "$problem_ir_sha256" \
              --quiet-json-summary ); \
            python3 scripts/analysis/fem_gpu_benchmark.py "${benchmark_args[@]}" --repeat 1 --output "$stem-warmup.csv" --cpu-gpu-summary-output "$stem-warmup-summary.json"; \
            python3 scripts/analysis/fem_gpu_benchmark.py "${benchmark_args[@]}" \
              --repeat "$FULLMAG_BENCH_REPEAT" \
              --output "$stem.csv" \
              --cpu-gpu-summary-output "$stem-summary.json" \
              --human-report-output "$stem.md" \
              --emit-best-demag-policy \
              --best-demag-policy-metric demag_solver_apply_wall_time_ms \
              --require-best-demag-policy \
              --require-stable-solver-mesh \
              --require-demag-converged \
              --require-cpu-gpu-consistency \
              --require-gpu-strict-residency \
              "${profile_args[@]}"; \
            input_csvs+=("$stem.csv"); \
          done; \
        done < <(python3 scripts/analysis/fem_gpu_benchmark.py --list-amg-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json); \
        if [ "${#input_csvs[@]}" -ne 6 ]; then echo "expected six measured AMG qualification CSVs" >&2; exit 2; fi; \
        joined_inputs="$(IFS=,; echo "${input_csvs[*]}")"; \
        python3 scripts/analysis/fem_gpu_benchmark.py \
          --amg-relax-qualification-inputs "$joined_inputs" \
          --amg-relax-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json \
          --amg-relax-qualification-output "$report_dir/qualification-summary.json" \
          --amg-relax-cpu-gpu-parity-passed \
          --amg-relax-pcg-symmetry-passed'

verify-fem-demag-mesh-airbox-convergence:
    just ensure-managed-fem-runtime
    just verify-fem-demag-poisson-contract-focused
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_BENCH_REPEAT="${FULLMAG_BENCH_REPEAT:-5}" \
      -e FULLMAG_BENCH_STEPS="${FULLMAG_BENCH_STEPS:-64}" \
      -e FULLMAG_BENCH_CASE_TIMEOUT_S="${FULLMAG_BENCH_CASE_TIMEOUT_S:-300}" \
      -e FULLMAG_HOST_UID="$(id -u)" \
      -e FULLMAG_HOST_GID="$(id -g)" \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        python3 scripts/test_validate_fem_demag_mesh_airbox_convergence.py; \
        report_dir=.fullmag/reports/fem-demag-mesh-airbox-convergence; \
        trap '\''chown -R "$FULLMAG_HOST_UID:$FULLMAG_HOST_GID" "$report_dir" 2>/dev/null || true'\'' EXIT; \
        rm -rf "$report_dir"; mkdir -p "$report_dir"; \
        while IFS=$'\''\t'\'' read -r resolution solver_mesh domain_hmax airbox_hmax solver_mesh_signature problem_ir_sha256; do \
          export FULLMAG_BENCH_DOMAIN_MESH="$solver_mesh" FULLMAG_BENCH_DOMAIN_HMAX="$domain_hmax" FULLMAG_BENCH_AIRBOX_HMAX="$airbox_hmax"; \
          stem="$report_dir/$resolution"; \
          benchmark_args=( \
            --meshes coarse \
            --scenarios box500_airbox_exchange_demag \
            --integrators heun \
            --backends fem_cpu,fem_gpu \
            --timestep-policies fixed \
            --relax-algorithms projected_gradient_bb,nonlinear_cg \
            --demag-solvers CG \
            --demag-preconditioners AMG \
            --demag-rtols 1e-12 \
            --demag-amg-relax-types 6 \
            --demag-amg-coarsenings 8 \
            --demag-amg-interpolations 6 \
            --demag-amg-aggressive-coarsenings 1 \
            --steps "$FULLMAG_BENCH_STEPS" \
            --relax-torque-tolerance-t 1e-4 \
            --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
            --expected-solver-mesh-signature "$solver_mesh_signature" \
            --qualification-fixture-problem-ir-sha256 "$problem_ir_sha256" \
            --quiet-json-summary ); \
          python3 scripts/analysis/fem_gpu_benchmark.py "${benchmark_args[@]}" \
            --repeat 1 \
            --output "$stem-warmup.csv" \
            --cpu-gpu-summary-output "$stem-warmup-summary.json"; \
          python3 scripts/analysis/fem_gpu_benchmark.py "${benchmark_args[@]}" \
            --repeat "$FULLMAG_BENCH_REPEAT" \
            --output "$stem.csv" \
            --cpu-gpu-summary-output "$stem-summary.json" \
            --human-report-output "$stem.md" \
            --require-stable-solver-mesh \
            --require-demag-converged \
            --require-cpu-gpu-consistency \
            --require-gpu-strict-residency; \
        done < <(python3 scripts/analysis/fem_gpu_benchmark.py --list-amg-qualification-fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json); \
        unset FULLMAG_BENCH_DOMAIN_MESH; \
        export FULLMAG_BENCH_DOMAIN_HMAX=1e-7 FULLMAG_BENCH_AIRBOX_HMAX=2.5e-7; \
        for airbox_scale in 1.0 1.5 2.0; do \
          stem="$report_dir/airbox-$airbox_scale"; \
          python3 scripts/analysis/fem_gpu_benchmark.py \
            --meshes coarse \
            --scenarios box500_airbox_exchange_demag \
            --integrators heun \
            --backends fem_cpu,fem_gpu \
            --timestep-policies fixed \
            --relax-algorithms nonlinear_cg \
            --demag-solvers CG \
            --demag-preconditioners AMG \
            --demag-rtols 1e-12 \
            --demag-amg-relax-types 6 \
            --demag-amg-coarsenings 8 \
            --demag-amg-interpolations 6 \
            --demag-amg-aggressive-coarsenings 1 \
            --steps "$FULLMAG_BENCH_STEPS" \
            --relax-torque-tolerance-t 1e-4 \
            --case-timeout-s "$FULLMAG_BENCH_CASE_TIMEOUT_S" \
            --airbox-extent-scale "$airbox_scale" \
            --repeat 1 \
            --reuse-generated-domain-mesh \
            --output "$stem.csv" \
            --cpu-gpu-summary-output "$stem-summary.json" \
            --require-stable-solver-mesh \
            --require-demag-converged \
            --require-cpu-gpu-consistency \
            --require-gpu-strict-residency \
            --quiet-json-summary; \
        done; \
        python3 scripts/validate_fem_demag_mesh_airbox_convergence.py \
          --fixture-suite examples/assets/fem_performance/amg_qualification_suite_v1.json \
          --mesh-input coarse:"$report_dir/coarse-warmup.csv":"$report_dir/coarse.csv" \
          --mesh-input medium:"$report_dir/medium-warmup.csv":"$report_dir/medium.csv" \
          --mesh-input fine:"$report_dir/fine-warmup.csv":"$report_dir/fine.csv" \
          --airbox-input 1.0:"$report_dir/airbox-1.0.csv" \
          --airbox-input 1.5:"$report_dir/airbox-1.5.csv" \
          --airbox-input 2.0:"$report_dir/airbox-2.0.csv" \
          --repeat "$FULLMAG_BENCH_REPEAT" \
          --output "$report_dir/qualification-summary.json"'

# This is deliberately fail-closed until the managed runtime can emit the
# prescribed-uniform single-evaluation matrix declared by the suite.  The
# legacy relaxed-box recipe above remains supplemental trend regression only.
verify-fem-demag-analytic-qualification artifact=".fullmag/reports/fem-demag-analytic-qualification/analytic-qualification.v1.json":
    just ensure-managed-fem-runtime
    just verify-fem-demag-poisson-contract-focused
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      fem-gpu bash -lc 'cd /workspace && set -euo pipefail; \
        python3 -m pytest -q -s tests/fem_demag_validation/test_acceptance.py scripts/test_validate_fem_demag_analytic_qualification.py scripts/test_validate_fem_demag_mesh_airbox_convergence.py; \
        report_dir=.fullmag/reports/fem-demag-analytic-qualification; \
        mkdir -p "$report_dir"; \
        python3 scripts/capture_source_snapshot_identity.py --repo-root /workspace --output "$report_dir/current-source-identity.v1.json"; \
        test -f .fullmag/runtimes/fem-gpu-host/manifest.json; \
        python3 scripts/validate_fem_demag_analytic_qualification.py \
          --suite examples/assets/fem_demag_analytic_qualification_suite_v1.json \
          --artifact "{{artifact}}" \
          --expected-source-identity "$report_dir/current-source-identity.v1.json" \
          --expected-runtime-manifest .fullmag/runtimes/fem-gpu-host/manifest.json \
          --output .fullmag/reports/fem-demag-analytic-qualification/summary.v1.json'

resource-first-gates mode="strict":
    if [ "{{mode}}" = "report" ]; then ./scripts/ci-resource-first-gates.sh --report; \
    else ./scripts/ci-resource-first-gates.sh --strict; fi

control-room session="":
    if [ -n "{{session}}" ]; then ./scripts/dev-control-room.sh "{{session}}"; else ./scripts/dev-control-room.sh; fi

control-room-v2:
    ./scripts/dev-control-room-v2.sh

control-room-stop:
    ./scripts/stop-control-room.sh

run-scratch-authoring-fdm-browser-smoke:
    pnpm --dir apps/control-room smoke:scratch-authoring-fdm

run-scratch-authoring-fem-browser-smoke fem_execution="cpu":
    case "{{fem_execution}}" in cpu|CPU) ;; *) echo "scratch FEM authoring smoke requires fem_execution=cpu" >&2; exit 2 ;; esac
    just ensure-managed-fem-runtime
    FULLMAG_FEM_EXECUTION=cpu pnpm --dir apps/control-room smoke:scratch-authoring-fem

verify-scratch-authoring-browser-matrix:
    node --test apps/control-room/scripts/lib/scratch-authoring-browser.test.mjs
    just run-scratch-authoring-fdm-browser-smoke
    just ensure-managed-fem-runtime
    just run-scratch-authoring-fem-browser-smoke fem_execution=cpu

run script:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag {{script}}

run-interactive script:
    just ensure-python
    just build fullmag
    just build-static-control-room
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag -i {{script}}

run-viewport-3d-smoke-disposable fixture="examples/fdm_cpu_relax_smoke.py" backend="fdm" device="cpu" web_port="3197" api_port="8197" smoke_command="smoke:viewport-3d" build_cpu_only="0" frontend_mode="static":
    just ensure-python
    just build fullmag "{{build_cpu_only}}"
    bash -euo pipefail -c '\
      fixture="$(realpath "{{fixture}}")"; \
      backend="{{backend}}"; device="{{device}}"; \
      case "$backend" in fdm|fem) ;; *) echo "unsupported backend: $backend" >&2; exit 2 ;; esac; \
      case "$device" in cpu|gpu) ;; *) echo "unsupported device: $device" >&2; exit 2 ;; esac; \
      case "{{frontend_mode}}" in static) frontend_arg=""; static_stamp="{{local_web_root}}/.build-stamp"; test -s "{{local_web_root}}/workspace/index.html" && test -f "$static_stamp" || { echo "static Control Room is missing; run just build-static-control-room first" >&2; exit 2; }; stale_path="$(find apps/control-room \( -path apps/control-room/node_modules -o -path apps/control-room/.next -o -path apps/control-room/out \) -prune -o -type f -newer "$static_stamp" -print -quit)"; test -z "$stale_path" || { echo "static Control Room is stale relative to $stale_path; run just build-static-control-room first" >&2; exit 2; } ;; dev) frontend_arg="--dev" ;; *) echo "unsupported frontend mode: {{frontend_mode}} (expected static or dev)" >&2; exit 2 ;; esac; \
      case "{{smoke_command}}" in smoke:viewport-3d|smoke:frozen-spins) ;; *) echo "unsupported smoke command: {{smoke_command}}" >&2; exit 2 ;; esac; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      smoke_dir="$(TMPDIR=/tmp mktemp -d)"; \
      if [ "$PNPM_CMD" = "corepack pnpm" ]; then mkdir -p "$smoke_dir/bin"; corepack enable --install-directory "$smoke_dir/bin"; export PATH="$smoke_dir/bin:$PATH"; PNPM_CMD=pnpm; fi; \
      smoke_script="$smoke_dir/$(basename "$fixture")"; \
      token="$(python3 -c "import uuid; print(uuid.uuid4())")"; \
      original_sha="$(sha256sum "$fixture" | cut -d " " -f1)"; \
      cp "$fixture" "$smoke_script"; \
      printf "%s\n" "$token" > "$smoke_dir/.fullmag-smoke-disposable"; \
      sim_pid=""; \
      cleanup() { \
        status=$?; trap - EXIT INT TERM; \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then kill "$sim_pid" >/dev/null 2>&1 || true; wait "$sim_pid" >/dev/null 2>&1 || true; fi; \
        post_sha="$(sha256sum "$fixture" | cut -d " " -f1)"; \
        rm -rf "$smoke_dir"; \
        if [ "$post_sha" != "$original_sha" ]; then echo "original smoke fixture changed: $fixture before=$original_sha after=$post_sha" >&2; exit 1; fi; \
        exit "$status"; \
      }; \
      trap cleanup EXIT INT TERM; \
      PATH="{{local_bin}}:$PATH" \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_API_PORT="{{api_port}}" \
      FULLMAG_FDM_EXECUTION="$device" \
      FULLMAG_FEM_EXECUTION="$device" \
      fullmag $frontend_arg --web-port "{{web_port}}" --backend "$backend" -i "$smoke_script" \
        > "$smoke_dir/fullmag.log" 2>&1 & \
      sim_pid=$!; \
      api_url="http://localhost:{{api_port}}"; web_url="http://localhost:{{web_port}}/workspace"; \
      for _ in $(seq 1 600); do \
        if curl -fsS "$api_url/v2/sessions/current" >/dev/null 2>&1 && curl -fsS "$web_url" >/dev/null 2>&1; then break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 120 "$smoke_dir/fullmag.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$api_url/v2/sessions/current" >/dev/null; \
      TMPDIR=/tmp \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_SMOKE_DISPOSABLE_SCRIPT_PATH="$smoke_script" \
      CONTROL_ROOM_SMOKE_DISPOSABLE_FIXTURE_TOKEN="$token" \
      CONTROL_ROOM_FROZEN_SPINS_REPORT_DIR="${CONTROL_ROOM_FROZEN_SPINS_REPORT_DIR:-$(pwd)/artifacts/qualification/frozen-spins/browser}" \
      $PNPM_CMD --dir apps/control-room "{{smoke_command}}"'

run-frozen-spins-authoring-fdm-browser-smoke web_port="3198" api_port="8198":
    CONTROL_ROOM_FROZEN_SPINS_AUTHORING_E2E=1 CONTROL_ROOM_FROZEN_SPINS_OBJECT_ID=frozen_smoke_box just run-viewport-3d-smoke-disposable examples/frozen_spins/fdm_cpu_browser_smoke.py fdm cpu {{web_port}} {{api_port}} smoke:frozen-spins 1 static

run-frozen-spins-authoring-fem-browser-smoke web_port="3199" api_port="8199":
    CONTROL_ROOM_FROZEN_SPINS_AUTHORING_E2E=1 CONTROL_ROOM_FROZEN_SPINS_OBJECT_ID=frozen_fem_smoke_box just run-viewport-3d-smoke-disposable examples/frozen_spins/fem_cpu_browser_smoke.py fem cpu {{web_port}} {{api_port}} smoke:frozen-spins 1 static

# Final single-grid FDM field gate: completed terminal fields only. The browser
# smoke never submits compute_fields; the disposable fixture owns its session.
run-fdm-terminal-webgl-gate-cpu web_port="" api_port="":
    bash -euo pipefail -c '\
      report_parent="${FULLMAG_FDM_TERMINAL_WEBGL_REPORT_ROOT:-.fullmag/reports/fdm-terminal-webgl-gate}"; mkdir -p "$report_parent"; \
      run_root="$(realpath "$(mktemp -d "$report_parent/cpu.run.XXXXXXXX")")"; \
      test -x "{{local_bin}}/fullmag" || { echo "managed Fullmag executable is unavailable: {{local_bin}}/fullmag" >&2; exit 2; }; \
      shared_python="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")/.fullmag/local/python/bin/python"; test -x "$shared_python" || { echo "shared managed Fullmag Python is unavailable: $shared_python" >&2; exit 2; }; \
      fixture="$(realpath examples/fdm_cpu_relax_smoke.py)"; \
      smoke_dir="$(mktemp -d)"; smoke_script="$smoke_dir/fdm_cpu_relax_smoke.py"; \
      token="$(python3 -c "import uuid; print(uuid.uuid4())")"; cp "$fixture" "$smoke_script"; printf "%s\\n" "$token" > "$smoke_dir/.fullmag-smoke-disposable"; \
      choose_port() { python3 -c "import socket; s=socket.socket(); s.bind((\"127.0.0.1\",0)); print(s.getsockname()[1]); s.close()"; }; \
      web_port="{{web_port}}"; api_port="{{api_port}}"; \
      case "$web_port" in web_port=*) web_port="${web_port#web_port=}" ;; esac; case "$api_port" in api_port=*) api_port="${api_port#api_port=}" ;; esac; \
      [ -n "$web_port" ] || web_port="$(choose_port)"; [ -n "$api_port" ] || api_port="$(choose_port)"; \
      while [ "$web_port" = "$api_port" ]; do api_port="$(choose_port)"; done; \
      sim_pid=""; cleanup() { status=$?; trap - EXIT INT TERM; if [ -n "$sim_pid" ] && kill -0 "$sim_pid" 2>/dev/null; then kill "$sim_pid" 2>/dev/null || true; wait "$sim_pid" 2>/dev/null || true; fi; rm -rf "$smoke_dir"; exit "$status"; }; trap cleanup EXIT INT TERM; \
      PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="$shared_python" FULLMAG_API_PORT="$api_port" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION=cpu \
      fullmag --dev --backend fdm --mode strict --precision double --web-port "$web_port" -i "$smoke_script" > "$run_root/fullmag.log" 2>&1 & sim_pid=$!; \
      api_url="http://127.0.0.1:$api_port"; web_url="http://127.0.0.1:$web_port/workspace"; \
      for _ in $(seq 1 600); do if curl -fsS "$api_url/v2/sessions/current/simulation/stages/execution" >/dev/null 2>&1 && curl -fsS "$web_url" >/dev/null 2>&1; then break; fi; if ! kill -0 "$sim_pid" 2>/dev/null; then tail -n 160 "$run_root/fullmag.log" >&2 || true; exit 1; fi; sleep 0.5; done; \
      CONTROL_ROOM_API_BASE_URL="$api_url" CONTROL_ROOM_URL="$web_url" CONTROL_ROOM_FDM_TERMINAL_WEBGL_ARTIFACT_DIR="$run_root/screenshots" CONTROL_ROOM_FDM_TERMINAL_WEBGL_EVIDENCE="$run_root/fdm-terminal-webgl-gate.json" \
      pnpm --dir apps/control-room smoke:fdm-terminal-webgl-gate; \
      python3 -c '"'"'import json,sys; value=json.load(open(sys.argv[1])); assert value["qualification_status"] == "passed_cpu_fdm_terminal"; assert value["no_manual_compute_fields"] is True'"'"' "$run_root/fdm-terminal-webgl-gate.json"; \
      printf "FDM terminal WebGL evidence: %s\\n" "$run_root/fdm-terminal-webgl-gate.json"'

run-fdm-multilayer-webgl-matrix-cpu web_port="" api_port="":
    bash -euo pipefail -c '\
      report_parent="${FULLMAG_FDM_MULTILAYER_REPORT_ROOT:-.fullmag/reports/fdm-multilayer}"; \
      mkdir -p "$report_parent"; \
      run_root="$(mktemp -d "$report_parent/webgl-matrix-cpu.run.XXXXXXXX")"; \
      scenario="tests/standard_problems/mumag/sp4/fdm/multilayer_convolution/scenario.py"; \
      evidence="$run_root/fdm-multilayer-webgl-matrix.json"; \
      manifest="$run_root/manifest.json"; \
      receipt_inputs="$run_root/receipt-inputs-sha256.txt"; \
      receipt_index="$run_root/receipt-index.v1.json"; \
      receipt_index_sha256="$run_root/receipt-index.v1.json.sha256"; \
      source_snapshot="$run_root/source-snapshot.v1.json"; \
      source_snapshot_post="$run_root/source-snapshot-post.v1.json"; \
      build_log="$run_root/fullmag-build.log"; \
      runtime_binary="{{local_bin}}/fullmag"; \
      runtime_binary_sha256=""; \
      cargo_target_root="${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/cargo-targets"; \
      cargo_target_dir="$cargo_target_root/fdm-multilayer-webgl-matrix-cpu-$(basename "$run_root")"; \
      sim_pid=""; \
      web_port=""; api_port=""; \
      reason_code="webgl_matrix_unclassified_failure"; \
      write_recipe_manifest() { \
        printf "{\"schema_version\":\"fdm_multilayer_webgl_matrix_recipe.v1\",\"status\":\"%s\",\"reason_code\":%s,\"exit_code\":%s,\"web_port\":%s,\"api_port\":%s,\"artifact_root\":\"%s\",\"evidence\":\"%s\",\"receipt_index\":\"%s\",\"receipt_index_sha256\":\"%s\"}\\n" "$outcome" "$reason_code_json" "$status" "$web_port_json" "$api_port_json" "$run_root" "$evidence" "$receipt_index" "$receipt_index_sha256" > "$manifest"; \
      }; \
      write_receipt_package() { \
        : > "$receipt_inputs"; \
        find "$run_root" -type f ! -path "$receipt_inputs" ! -path "$receipt_index" ! -path "$receipt_index_sha256" -print0 | sort -z | while IFS= read -r -d "" artifact; do artifact_sha256="$(sha256sum "$artifact" | cut -d " " -f1)"; artifact_relative="${artifact#"$run_root"/}"; printf "%s  %s\\n" "$artifact_sha256" "$artifact_relative" >> "$receipt_inputs"; done; \
        evidence_sha256="$(sha256sum "$evidence" | cut -d " " -f1)"; \
        manifest_sha256="$(sha256sum "$manifest" | cut -d " " -f1)"; \
        receipt_inputs_sha256="$(sha256sum "$receipt_inputs" | cut -d " " -f1)"; \
        receipt_input_count="$(wc -l < "$receipt_inputs" | tr -d " ")"; \
        printf "{\"schema_version\":\"fdm_multilayer_webgl_receipt.v1\",\"receipt_status\":\"sealed\",\"source_identity\":{\"git_commit\":\"%s\",\"worktree_state\":\"%s\",\"source_snapshot_sha256\":\"%s\"},\"runtime_binary\":{\"path\":\"%s\",\"sha256\":\"%s\"},\"evidence\":{\"path\":\"fdm-multilayer-webgl-matrix.json\",\"sha256\":\"%s\"},\"manifest\":{\"path\":\"manifest.json\",\"sha256\":\"%s\"},\"package_inputs\":{\"path\":\"receipt-inputs-sha256.txt\",\"sha256\":\"%s\",\"count\":%s}}\\n" "${source_commit:-}" "${source_worktree_state:-}" "${source_snapshot_sha256:-}" "$runtime_binary" "$runtime_binary_sha256" "$evidence_sha256" "$manifest_sha256" "$receipt_inputs_sha256" "$receipt_input_count" > "$receipt_index"; \
        sha256sum "$receipt_index" > "$receipt_index_sha256"; \
      }; \
      finish() { \
        status=$?; trap - EXIT INT TERM; \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then kill "$sim_pid" >/dev/null 2>&1 || true; wait "$sim_pid" >/dev/null 2>&1 || true; fi; \
        if [ -f "$source_snapshot" ] && [ ! -f "$source_snapshot_post" ]; then \
          if ! "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$source_snapshot" --output "$source_snapshot_post" >/dev/null 2>&1; then \
            status=3; \
            reason_code="source_drift_after_runtime"; \
            printf "{\"schema_version\":\"fdm_multilayer_webgl_matrix_blocked.v1\",\"qualification_status\":\"blocked\",\"qualification_claim\":null,\"reason_code\":\"source_drift_after_runtime\"}\n" > "$evidence"; \
          fi; \
        fi; \
        if [ -n "$runtime_binary_sha256" ] && [ -f "$runtime_binary" ]; then \
          runtime_binary_sha256_post="$(sha256sum "$runtime_binary" | cut -d " " -f1)"; \
          if [ "$runtime_binary_sha256_post" != "$runtime_binary_sha256" ]; then \
            status=3; \
            reason_code="runtime_binary_changed_after_build"; \
            printf "{\"schema_version\":\"fdm_multilayer_webgl_matrix_blocked.v1\",\"qualification_status\":\"blocked\",\"qualification_claim\":null,\"reason_code\":\"runtime_binary_changed_after_build\"}\n" > "$evidence"; \
          fi; \
        fi; \
        outcome=failed; reason_code_json="\"$reason_code\""; if [ "$status" -eq 0 ]; then outcome=passed; reason_code_json=null; fi; \
        if [ ! -e "$evidence" ]; then printf "{\"schema_version\":\"fdm_multilayer_webgl_matrix_recipe.v1\",\"qualification_status\":\"blocked\",\"reason_code\":\"%s\",\"exit_code\":%s,\"artifact_root\":\"%s\"}\\n" "$reason_code" "$status" "$run_root" > "$evidence"; fi; \
        web_port_json=null; if [ -n "$web_port" ]; then web_port_json="$web_port"; fi; \
        api_port_json=null; if [ -n "$api_port" ]; then api_port_json="$api_port"; fi; \
        write_recipe_manifest; \
        if ! write_receipt_package; then \
          status=3; outcome=failed; reason_code="webgl_receipt_package_failed"; reason_code_json="\"$reason_code\""; \
          printf "{\"schema_version\":\"fdm_multilayer_webgl_matrix_blocked.v1\",\"qualification_status\":\"blocked\",\"qualification_claim\":null,\"reason_code\":\"webgl_receipt_package_failed\"}\\n" > "$evidence"; \
          write_recipe_manifest; \
          write_receipt_package || true; \
        fi; \
        chmod -R a-w "$run_root" 2>/dev/null || true; \
        exit "$status"; \
      }; \
      trap finish EXIT INT TERM; \
      mkdir -p "$cargo_target_dir" > "$build_log" 2>&1; \
      just ensure-python >> "$build_log" 2>&1; \
      "{{repo_python}}" scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$source_snapshot" >> "$build_log" 2>&1; \
      source_commit="$(jq -er '.head_commit_full' "$source_snapshot")"; \
      source_worktree_state="$(jq -er "if .source_snapshot_dirty then \"dirty\" else \"clean\" end" "$source_snapshot")"; \
      source_snapshot_sha256="$(jq -er '.source_snapshot_sha256' "$source_snapshot")"; \
      FULLMAG_SOURCE_GIT_COMMIT="$source_commit" FULLMAG_SOURCE_WORKTREE_STATE="$source_worktree_state" FULLMAG_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" FULLMAG_CARGO_TARGET_DIR="$cargo_target_dir" just build fullmag 1 >> "$build_log" 2>&1; \
      runtime_binary_sha256="$(sha256sum "$runtime_binary" | cut -d " " -f1)"; \
      select_free_port() { python3 -c "import socket; sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM); sock.bind((\"127.0.0.1\", 0)); print(sock.getsockname()[1]); sock.close()"; }; \
      web_port="{{web_port}}"; api_port="{{api_port}}"; \
      case "$web_port" in web_port=*) web_port="$(printf "%s" "$web_port" | cut -d= -f2-)" ;; esac; \
      case "$api_port" in api_port=*) api_port="$(printf "%s" "$api_port" | cut -d= -f2-)" ;; esac; \
      if [ -z "$web_port" ]; then web_port="$(select_free_port)"; fi; \
      if [ -z "$api_port" ]; then api_port="$(select_free_port)"; fi; \
      while [ "$api_port" = "$web_port" ]; do api_port="$(select_free_port)"; done; \
      assert_owned_listener() { \
        port="$1"; label="$2"; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then echo "owned fullmag process exited before $label readiness" >&2; return 1; fi; \
        listener_pids="$(lsof -nP -t -iTCP:"$port" -sTCP:LISTEN 2>/dev/null || true)"; \
        if [ -z "$listener_pids" ]; then return 1; fi; \
        for listener_pid in $listener_pids; do \
          listener_sid="$(ps -o sid= -p "$listener_pid" | tr -d " " || true)"; \
          if [ -z "$listener_sid" ] || [ "$listener_sid" != "$sim_sid" ]; then echo "refusing $label listener pid=$listener_pid sid=$listener_sid; expected owned sid=$sim_sid" >&2; return 1; fi; \
        done; \
      }; \
      if ! command -v pnpm >/dev/null 2>&1 || ! command -v lsof >/dev/null 2>&1 || ! command -v setsid >/dev/null 2>&1; then echo "pnpm, lsof, and setsid are required for owned WebGL qualification" >&2; exit 127; fi; \
      setsid env \
      PATH="{{local_bin}}:$PATH" \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_API_PORT="$api_port" \
      FULLMAG_FDM_EXECUTION=cpu \
      fullmag --dev -i "$scenario" --backend fdm --mode strict --precision double --web-port "$web_port" \
        > "$run_root/fullmag.log" 2>&1 & \
      sim_pid=$!; \
      sim_sid="$(ps -o sid= -p "$sim_pid" | tr -d " ")"; \
      if [ -z "$sim_sid" ]; then echo "cannot resolve owned fullmag session id" >&2; exit 1; fi; \
      api_url="http://localhost:$api_port"; \
      web_url="http://localhost:$web_port/workspace"; \
      ready=""; \
      for _ in $(seq 1 600); do \
        if assert_owned_listener "$api_port" "API status" && \
          curl -fsS "$api_url/v2/sessions/current/status" > "$run_root/api-status.json" 2>/dev/null && \
          assert_owned_listener "$api_port" "multilayer layout" && \
          curl -fsS "$api_url/v2/sessions/current/data/domain/fdm-multilayer-layout" > "$run_root/fdm-multilayer-layout.json" 2>/dev/null && \
          assert_owned_listener "$web_port" "workspace UI" && \
          curl -fsS "$web_url" > "$run_root/workspace.html" 2>/dev/null && \
          python3 -c '"'"'import json, sys; status = json.load(open(sys.argv[1], encoding="utf-8")); layout = json.load(open(sys.argv[2], encoding="utf-8")); airbox = layout.get("airbox") or {}; assert status.get("solver", {}).get("state") == "completed"; assert layout.get("available") is True; assert layout.get("schema_version") == "fdm-multilayer-layout.v1"; assert airbox.get("carrier_available") is True; assert airbox.get("h_demag_available") is True; assert airbox.get("carrier_fingerprint")'"'"' "$run_root/api-status.json" "$run_root/fdm-multilayer-layout.json"; then ready=1; break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 120 "$run_root/fullmag.log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      if [ "$ready" != 1 ]; then echo "FDM multilayer completed solver/Airbox carrier did not become ready" >&2; exit 1; fi; \
      assert_owned_listener "$api_port" "smoke API"; \
      assert_owned_listener "$web_port" "smoke UI"; \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_FDM_MULTILAYER_EXPECTED_GIT_COMMIT="$source_commit" \
      CONTROL_ROOM_FDM_MULTILAYER_EXPECTED_WORKTREE_STATE="$source_worktree_state" \
      CONTROL_ROOM_FDM_MULTILAYER_EXPECTED_SOURCE_SNAPSHOT_SHA256="$source_snapshot_sha256" \
      CONTROL_ROOM_FDM_MULTILAYER_EXPECTED_SOURCE_SNAPSHOT_PATH="$source_snapshot" \
      CONTROL_ROOM_FDM_MULTILAYER_EXPECTED_RUNTIME_BINARY_SHA256="$runtime_binary_sha256" \
      CONTROL_ROOM_FDM_MULTILAYER_DIAGNOSTIC_READBACK_MODE=per-case \
      CONTROL_ROOM_FDM_MULTILAYER_MATRIX_ARTIFACT_DIR="$run_root/screenshots" \
      CONTROL_ROOM_FDM_MULTILAYER_MATRIX_EVIDENCE="$evidence" \
      pnpm --dir apps/control-room smoke:fdm-multilayer-webgl-matrix; \
      python3 -c '"'"'import json, sys; evidence = json.load(open(sys.argv[1], encoding="utf-8")); assert evidence.get("qualification_status") == "passed_cpu_fp64_browser_fallback"; assert evidence.get("diagnostic_only") is not True'"'"' "$evidence"; \
      find "$run_root/screenshots" -name "*.png" -print -quit | grep -q .'

run-headless script:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag {{script}} --headless --json

# Run headless without 3D preview or chart data (no rendering overhead â€” good for benchmarks)
run-headless-bench script:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    fullmag {{script}} --headless --json

[private]
fullmag-reference opt_1="" opt_2="" opt_3="" opt_4="" opt_5="" opt_6="" opt_7="" opt_8="":
    bash -euo pipefail -c '\
      r="{{repo_root}}"; build="false"; force="false"; windows="false"; frontend="dev"; backend="auto"; device="auto"; run_mode="interactive"; script=""; web_port="0"; skip_local_changes="false"; seen_options=""; \
      for raw in "{{opt_1}}" "{{opt_2}}" "{{opt_3}}" "{{opt_4}}" "{{opt_5}}" "{{opt_6}}" "{{opt_7}}" "{{opt_8}}"; do \
        [ -n "$raw" ] || continue; \
        key="${raw%%=*}"; value="$raw"; if [ "$key" != "$raw" ]; then value="${raw#*=}"; fi; \
        key_lc="$(printf "%s" "$key" | tr "[:upper:]" "[:lower:]")"; value_lc="$(printf "%s" "$value" | tr "[:upper:]" "[:lower:]")"; \
        option_id=""; \
        case "$key_lc" in \
          --build|build|true|false) option_id="build" ;; \
          --windows|windows) option_id="windows" ;; \
          --force|force) option_id="force" ;; \
          --skip_local_changes|skip_local_changes|--skip-local-changes|skip-local-changes) option_id="skip_local_changes" ;; \
          --frontend|frontend|ui|--static|static|--dev|dev) option_id="frontend" ;; \
          --backend|--discretization|--engine|backend|discretization|engine|--fem|fem|--fdm|fdm|--auto|auto) option_id="backend" ;; \
          --device|--execution|device|execution|--gpu|gpu|--cpu|cpu) option_id="device" ;; \
          --mode|--run_mode|mode|run_mode|--interactive|-i|interactive|--headless|headless) option_id="run_mode" ;; \
          --script|script) option_id="script" ;; \
          --web_port|--web-port|--port|web_port|web-port|port) option_id="web_port" ;; \
        esac; \
        if [ -n "$option_id" ]; then \
          case ",$seen_options," in *",$option_id,"*) echo "duplicate fullmag option: $raw" >&2; exit 2 ;; esac; \
          seen_options="${seen_options},${option_id}"; \
        fi; \
        case "$key_lc" in \
          --build|build) build="$value_lc" ;; \
          --windows|windows) windows="$value_lc" ;; \
          --force|force) if [ "$key" = "$raw" ]; then force="true"; else force="$value_lc"; fi ;; \
          --skip_local_changes|skip_local_changes|--skip-local-changes|skip-local-changes) if [ "$key" = "$raw" ]; then skip_local_changes="true"; else skip_local_changes="$value_lc"; fi ;; \
          --frontend|frontend|ui) frontend="$value_lc" ;; \
          --backend|--discretization|--engine|backend|discretization|engine) backend="$value_lc" ;; \
          --device|--execution|device|execution) device="$value_lc" ;; \
          --mode|--run_mode|mode|run_mode) run_mode="$value_lc" ;; \
          --script|script) script="$value" ;; \
          --web_port|--web-port|--port|web_port|web-port|port) web_port="$value" ;; \
          --static|static) frontend="static" ;; \
          --dev|dev) frontend="dev" ;; \
          --fem|fem) backend="fem" ;; \
          --fdm|fdm) backend="fdm" ;; \
          --auto|auto) backend="auto" ;; \
          --gpu|gpu) device="gpu" ;; \
          --cpu|cpu) device="cpu" ;; \
          --interactive|-i|interactive) run_mode="interactive" ;; \
          --headless|headless) run_mode="headless" ;; \
          true|false) build="$key_lc" ;; \
          *) \
            case "$raw" in -*|*=*) echo "unknown fullmag option: $raw" >&2; exit 2 ;; esac; \
            if [ -n "$script" ]; then echo "multiple script paths supplied: $script and $raw" >&2; exit 2; fi; \
            case "$raw" in *.py|*/*|*\\*) script="$raw" ;; *) echo "unknown fullmag argument: $raw (expected a .py script path or a named option)" >&2; exit 2 ;; esac; \
            ;; \
        esac; \
      done; \
      case "$build" in 1|true|yes|on) build="true" ;; 0|false|no|off) build="false" ;; *) echo "unsupported build value: $build (expected true or false)" >&2; exit 2 ;; esac; \
      case "$windows" in 1|true|yes|on) windows="true" ;; 0|false|no|off) windows="false" ;; *) echo "unsupported windows value: $windows (expected true or false)" >&2; exit 2 ;; esac; \
      case "$force" in 1|true|yes|on) force="true"; build="true" ;; 0|false|no|off) force="false" ;; *) echo "unsupported force value: $force (expected true or false)" >&2; exit 2 ;; esac; \
      case "$skip_local_changes" in 1|true|yes|on) skip_local_changes="true" ;; 0|false|no|off) skip_local_changes="false" ;; *) echo "unsupported skip_local_changes value: $skip_local_changes (expected true or false)" >&2; exit 2 ;; esac; \
      case "$frontend" in static|dev) ;; *) echo "unsupported frontend mode: $frontend (expected static or dev)" >&2; exit 2 ;; esac; \
      case "$backend" in fem|fdm|auto) ;; *) echo "unsupported backend: $backend (expected fem, fdm, or auto)" >&2; exit 2 ;; esac; \
      case "$device" in gpu|cpu|auto) ;; *) echo "unsupported device: $device (expected gpu, cpu, or auto)" >&2; exit 2 ;; esac; \
      case "$run_mode" in interactive|headless) ;; *) echo "unsupported run mode: $run_mode (expected interactive or headless)" >&2; exit 2 ;; esac; \
      if [ -z "$script" ]; then echo "missing script path; example: just fullmag-reference windows=True build=True dev fdm gpu ./examples/permalloy_layer_bimeron_prism_single_layer_relax_300nm.py" >&2; exit 2; fi; \
      if [ ! -f "$script" ]; then echo "script not found: $script" >&2; exit 2; fi; \
      skip_local_changes_args=(); if [ "$skip_local_changes" = "true" ]; then skip_local_changes_args=(-SkipLocalChanges); fi; \
      host_windows="false"; \
      case "$(uname -s 2>/dev/null || true)" in MINGW*|MSYS*|CYGWIN*) host_windows="true" ;; esac; \
      if [ "$backend" = "fem" ] && { [ "$windows" = "true" ] || [ "$host_windows" = "true" ]; }; then \
        case ",$seen_options," in *",web_port,"*) ;; *) web_port="0" ;; esac; \
        exec powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "$r/scripts/windows/run_fullmag_fem.ps1" -BuildMode "$build" -Frontend "$frontend" -Backend "$backend" -Device "$device" -RunMode "$run_mode" -ScriptPath "$script" -WebPort "$web_port" "${skip_local_changes_args[@]}"; \
      fi; \
      if [ "$windows" = "true" ] || [ "$host_windows" = "true" ]; then \
        case ",$seen_options," in *",web_port,"*) ;; *) web_port="3100" ;; esac; \
        exec powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "$r/scripts/windows/run_fullmag.ps1" -BuildMode "$build" -Frontend "$frontend" -Backend "$backend" -Device "$device" -RunMode "$run_mode" -ScriptPath "$script" -WebPort "$web_port" "${skip_local_changes_args[@]}"; \
      fi; \
      if [ "$build" = "true" ]; then just ensure-python; elif [ ! -x "$r/.fullmag/local/python/bin/python" ]; then echo "Python env is missing; run with build=True or force=True once." >&2; exit 2; fi; \
      if [ "$frontend" = "static" ]; then \
        if [ "$force" = "true" ]; then make web-build-static; \
        elif [ "$build" = "true" ]; then just build-static-control-room; \
        elif [ ! -f "$r/.fullmag/local/web/index.html" ] && [ ! -f "$r/apps/control-room/out/index.html" ]; then echo "Static control room is missing; run with build=True or force=True once." >&2; exit 2; fi; \
      fi; \
      if [ "$backend" = "fem" ]; then \
        runtime_copy_helper="$r/scripts/lib/runtime_bundle_copy.sh"; \
        test -f "$runtime_copy_helper" || { echo "managed FEM runtime copy helper is missing: $runtime_copy_helper" >&2; exit 2; }; \
        if [ "$force" = "true" ]; then just rebuild-fem-runtime; else just ensure-managed-fem-runtime; fi; \
        bin="{{gpu_runtime_bin}}"; path_prefix=""; \
      else \
        if [ "$force" = "true" ]; then \
          if [ "$backend" = "fdm" ]; then FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 just build fullmag; else just build fullmag; fi; \
        elif [ "$build" = "true" ]; then \
          if [ "$backend" = "fdm" ]; then FULLMAG_SKIP_MANAGED_FEM_GPU_EXPORT=1 just build fullmag; else just build fullmag; fi; \
        elif [ ! -x "$r/.fullmag/local/bin/fullmag" ]; then echo "Fullmag binary is missing; run with build=True or force=True once." >&2; exit 2; fi; \
        bin="$r/.fullmag/local/bin/fullmag"; path_prefix="$r/.fullmag/local/bin:$PATH"; \
      fi; \
      env_args=(FULLMAG_PYTHON="$r/.fullmag/local/python/bin/python"); \
      if [ -n "$path_prefix" ]; then env_args+=(PATH="$path_prefix"); fi; \
      if [ "$run_mode" = "headless" ]; then env_args+=(FULLMAG_API_PORT=0); fi; \
      if [ "$backend" = "fem" ]; then env_args+=(FULLMAG_FDM_EXECUTION=cpu); fi; \
      if [ "$backend" = "fem" ] && [ "$device" != "auto" ]; then env_args+=(FULLMAG_FEM_EXECUTION="$device" FULLMAG_RELAX_DEVICE="$device"); fi; \
      if [ "$backend" = "fdm" ] && [ "$device" != "auto" ]; then env_args+=(FULLMAG_FDM_EXECUTION="$device"); fi; \
      cli_args=("$script"); \
      if [ "$backend" != "auto" ]; then cli_args+=(--backend "$backend"); fi; \
      if [ "$run_mode" = "headless" ]; then cli_args+=(--headless --json); else if [ "$frontend" = "dev" ]; then cli_args=(--dev -i "${cli_args[@]}"); else cli_args=(-i "${cli_args[@]}"); fi; cli_args+=(--web-port "$web_port"); fi; \
      env "${env_args[@]}" "$bin" "${cli_args[@]}"'

run-fdm-cpu-smoke:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    fullmag examples/fdm_cpu_relax_smoke.py --backend fdm --headless --json

run-fdm-hysteresis-smoke:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    fullmag examples/fdm_hysteresis_smoke.py --backend fdm --headless --json

run-fdm-hysteresis-snapshot-smoke:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    fullmag examples/fdm_hysteresis_snapshot_smoke.py --backend fdm --headless --json

_run-hysteresis-waveguide-managed-headless device="cpu":
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      device="{{device}}"; \
      case "$device" in cpu|gpu) ;; *) echo "unsupported FEM execution mode: $device (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_FDM_EXECUTION=cpu \
      FULLMAG_FEM_EXECUTION="$device" \
      FULLMAG_RELAX_DEVICE="$device" \
      "{{gpu_runtime_bin}}" \
      examples/hysteresis_waveguide_300x50x10nm.py \
      --backend fem \
      --headless \
      --json'

run-hysteresis-waveguide-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50 FULLMAG_HYSTERESIS_MAX_STEPS=25 \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

run-hysteresis-waveguide-gpu-smoke:
    just run-hysteresis-waveguide-smoke gpu

run-hysteresis-waveguide-playback-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50 FULLMAG_HYSTERESIS_MAX_STEPS=25 \
    FULLMAG_HYSTERESIS_MAGNETIZATION_STORAGE=every_step \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

run-hysteresis-waveguide-gpu-playback-smoke:
    just run-hysteresis-waveguide-playback-smoke gpu

verify-hysteresis-playback-artifacts artifacts_dir:
    python3 scripts/verify_hysteresis_playback_artifacts.py "{{artifacts_dir}}"

verify-hysteresis-points-chart-data artifacts_dir:
    python3 scripts/verify_hysteresis_points_chart_data.py "{{artifacts_dir}}"

verify-hysteresis-fdm-playback-runtime:
    just ensure-python
    just build fullmag
    rm -rf .fullmag/reports/hysteresis-fdm-playback-runtime
    mkdir -p .fullmag/reports/hysteresis-fdm-playback-runtime
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    fullmag examples/fdm_hysteresis_snapshot_smoke.py \
      --backend fdm \
      --headless \
      --json \
      --output-dir .fullmag/reports/hysteresis-fdm-playback-runtime/artifacts
    python3 scripts/verify_hysteresis_points_chart_data.py \
      .fullmag/reports/hysteresis-fdm-playback-runtime/artifacts
    python3 scripts/verify_hysteresis_playback_artifacts.py \
      .fullmag/reports/hysteresis-fdm-playback-runtime/artifacts

verify-hysteresis-waveguide-playback-runtime device="cpu":
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION="{{device}}" \
      -e FULLMAG_RELAX_DEVICE="{{device}}" \
      -e FULLMAG_DISABLE_CHARTS=1 \
      -e FULLMAG_DISABLE_PREVIEW_3D=1 \
      -e FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50 \
      -e FULLMAG_HYSTERESIS_MAX_STEPS=1 \
      -e FULLMAG_HYSTERESIS_MAGNETIZATION_STORAGE=every_step \
      fem-gpu bash -lc 'cd /workspace && \
        rm -rf .fullmag/reports/hysteresis-waveguide-playback-runtime && \
        mkdir -p .fullmag/reports/hysteresis-waveguide-playback-runtime && \
        .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu \
          examples/hysteresis_waveguide_300x50x10nm.py \
          --backend fem \
          --headless \
          --json \
          --output-dir .fullmag/reports/hysteresis-waveguide-playback-runtime/artifacts && \
        python3 scripts/verify_hysteresis_points_chart_data.py \
          .fullmag/reports/hysteresis-waveguide-playback-runtime/artifacts && \
        python3 scripts/verify_hysteresis_playback_artifacts.py \
          .fullmag/reports/hysteresis-waveguide-playback-runtime/artifacts'

verify-hysteresis-waveguide-playback-data-plane api_url="http://localhost:8081" artifact_dir=".fullmag/reports/hysteresis-waveguide-playback-runtime/artifacts":
    python3 scripts/verify_hysteresis_points_chart_data.py "{{artifact_dir}}"
    python3 scripts/verify_hysteresis_playback_artifacts.py "{{artifact_dir}}"
    python3 scripts/verify_hysteresis_playback_data_plane.py "{{api_url}}" "{{artifact_dir}}"

verify-hysteresis-waveguide-browser-replay device="cpu" api_port="8181" web_port="3191":
    just verify-hysteresis-waveguide-playback-runtime "{{device}}"
    bash -euo pipefail -c '\
      api_port="{{api_port}}"; \
      web_port="{{web_port}}"; \
      api_url="http://localhost:${api_port}"; \
      web_url="http://localhost:${web_port}/workspace"; \
      artifact_dir=".fullmag/reports/hysteresis-waveguide-playback-runtime/artifacts"; \
      if [ ! -d "$artifact_dir" ]; then echo "missing hysteresis artifact dir: $artifact_dir" >&2; exit 2; fi; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      mkdir -p .fullmag/logs; \
      api_pid=""; web_pid=""; \
      cleanup() { \
        if [ -n "$web_pid" ] && kill -0 "$web_pid" >/dev/null 2>&1; then kill "$web_pid" >/dev/null 2>&1 || true; fi; \
        if [ -n "$api_pid" ] && kill -0 "$api_pid" >/dev/null 2>&1; then kill "$api_pid" >/dev/null 2>&1 || true; fi; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_API_PORT="$api_port" CARGO_TARGET_DIR=.fullmag/codex-target cargo +nightly run -p fullmag-api \
        > .fullmag/logs/hysteresis-waveguide-browser-replay-api.log 2>&1 & \
      api_pid=$!; \
      for i in $(seq 1 600); do \
        curl -fsS "$api_url/healthz" >/dev/null 2>&1 && break; \
        if ! kill -0 "$api_pid" >/dev/null 2>&1; then echo "fullmag-api exited early; see .fullmag/logs/hysteresis-waveguide-browser-replay-api.log" >&2; exit 1; fi; \
        sleep 0.2; \
      done; \
      curl -fsS "$api_url/healthz" >/dev/null 2>&1 || { echo "fullmag-api did not become ready at $api_url" >&2; exit 1; }; \
      python3 scripts/verify_hysteresis_playback_data_plane.py "$api_url" "$artifact_dir"; \
      NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL="$api_url" \
      NEXT_PUBLIC_RUNTIME_HTTP_BASE="$api_url" \
      NEXT_PUBLIC_API_URL="$api_url" \
      NEXT_PUBLIC_FULLMAG_API_URL="$api_url" \
      FULLMAG_API_URL="$api_url" \
      FULLMAG_API_PROXY_TARGET="$api_url" \
      $PNPM_CMD --dir apps/control-room dev --hostname 127.0.0.1 --port "$web_port" \
        > .fullmag/logs/hysteresis-waveguide-browser-replay-web.log 2>&1 & \
      web_pid=$!; \
      for i in $(seq 1 600); do \
        curl -fsS "$web_url" >/dev/null 2>&1 && break; \
        if ! kill -0 "$web_pid" >/dev/null 2>&1; then echo "control-room dev server exited early; see .fullmag/logs/hysteresis-waveguide-browser-replay-web.log" >&2; exit 1; fi; \
        sleep 0.2; \
      done; \
      curl -fsS "$web_url" >/dev/null 2>&1 || { echo "control-room did not become ready at $web_url" >&2; exit 1; }; \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_SMOKE_HYSTERESIS_REPLAY=1 \
      CONTROL_ROOM_SMOKE_HYSTERESIS_REPLAY_ONLY=1 \
      CONTROL_ROOM_SMOKE_HYSTERESIS_STAGE_ID=stage_0 \
      CONTROL_ROOM_SMOKE_HYSTERESIS_POINT_ID=0 \
      CONTROL_ROOM_SMOKE_HYSTERESIS_SNAPSHOT_ID=hysteresis_point_001 \
      CONTROL_ROOM_SMOKE_SKIP_CAMERA_GESTURES=1 \
      $PNPM_CMD --dir apps/control-room smoke:viewport-3d'

run-hysteresis-waveguide-angular-family-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50 FULLMAG_HYSTERESIS_MAX_STEPS=25 \
    FULLMAG_HYSTERESIS_ANGULAR_FAMILY=1 \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

run-hysteresis-waveguide-gpu-angular-family-smoke:
    just run-hysteresis-waveguide-angular-family-smoke gpu

verify-hysteresis-angular-family-artifacts artifacts_dir:
    python3 scripts/verify_hysteresis_angular_family_artifacts.py "{{artifacts_dir}}"

run-hysteresis-waveguide-projection-benchmark-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50,0,50 FULLMAG_HYSTERESIS_MAX_STEPS=1 \
    FULLMAG_HYSTERESIS_ANGULAR_FAMILY=1 \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

verify-hysteresis-projection-benchmark artifacts_dir:
    python3 scripts/verify_hysteresis_projection_benchmark.py "{{artifacts_dir}}"

run-hysteresis-waveguide-saturation-limit-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=0 FULLMAG_HYSTERESIS_MAX_STEPS=1 \
    FULLMAG_HYSTERESIS_SATURATION_PROBE=1 \
    FULLMAG_HYSTERESIS_SATURATION_MAX_FIELD_MT=10 \
    FULLMAG_HYSTERESIS_SATURATION_SUSCEPTIBILITY_THRESHOLD=1e-12 \
    FULLMAG_HYSTERESIS_SATURATION_TRANSVERSE_THRESHOLD=1e-12 \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

run-hysteresis-waveguide-gpu-saturation-limit-smoke:
    just run-hysteresis-waveguide-saturation-limit-smoke gpu

verify-hysteresis-saturation-limit artifacts_dir:
    python3 scripts/verify_hysteresis_saturation_limit_artifacts.py "{{artifacts_dir}}"

run-hysteresis-waveguide-minor-loop-smoke device="cpu":
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    FULLMAG_HYSTERESIS_FIELD_VALUES_MT=50,0,-50 FULLMAG_HYSTERESIS_MAX_STEPS=1 \
    FULLMAG_HYSTERESIS_MINOR_LOOP=1 \
    FULLMAG_HYSTERESIS_MINOR_REVERSAL_MT=50 \
    FULLMAG_HYSTERESIS_MINOR_RETURN_MT=-25 \
    just _run-hysteresis-waveguide-managed-headless "{{device}}"

run-hysteresis-waveguide-gpu-minor-loop-smoke:
    just run-hysteresis-waveguide-minor-loop-smoke gpu

verify-hysteresis-minor-loop artifacts_dir:
    python3 scripts/verify_hysteresis_minor_loop_artifacts.py "{{artifacts_dir}}"

run-hysteresis-fdm-macrospin-sw-smoke:
    just ensure-python
    just build fullmag
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_HYSTERESIS_MAX_STEPS=2000 \
    fullmag examples/hysteresis_fdm_macrospin_stoner_wohlfarth.py --backend fdm --headless --json

verify-hysteresis-fdm-macrospin-sw artifacts_dir:
    python3 scripts/verify_hysteresis_fdm_macrospin_sw_artifacts.py "{{artifacts_dir}}"

run-hysteresis-fdm-thinfilm-oop-ip-smoke:
    just ensure-python
    just build fullmag
    FULLMAG_DISABLE_CHARTS=1 FULLMAG_DISABLE_PREVIEW_3D=1 \
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_HYSTERESIS_MAX_STEPS=200 \
    fullmag examples/hysteresis_fdm_thinfilm_oop_ip_validation.py --backend fdm --headless --json

verify-hysteresis-fdm-thinfilm-oop-ip artifacts_dir:
    python3 scripts/verify_hysteresis_fdm_thinfilm_oop_ip_artifacts.py "{{artifacts_dir}}"

verify-hysteresis-publication-suite manifest:
    python3 scripts/verify_hysteresis_publication_suite.py "{{manifest}}"

verify-hysteresis-metrics-parity manifest:
    python3 scripts/verify_hysteresis_metrics_parity.py "{{manifest}}"

run-permalloy-box-relax-fdm web_port="3100":
    just run-permalloy-box-relax-fdm-interactive "{{web_port}}"

run-permalloy-box-relax-fdm-interactive web_port="3100" cpu_threads="auto":
    just ensure-python
    just build fullmag
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    PATH="{{local_bin}}:$PATH" \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    fullmag --dev -i examples/permalloy_box_relax_300x1000x10nm_fdm.py --backend fdm --web-port "{{web_port}}"

run-permalloy-box-relax-fdm-ui web_port="3100" cpu_threads="auto":
    just run-permalloy-box-relax-fdm-interactive "{{web_port}}" "{{cpu_threads}}"

run-permalloy-box-relax-fdm-headless cpu_threads="auto":
    just ensure-python
    just build fullmag
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    PATH="{{local_bin}}:$PATH" \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    FULLMAG_DISABLE_CHARTS=1 \
    FULLMAG_DISABLE_PREVIEW_3D=1 \
    fullmag examples/permalloy_box_relax_300x1000x10nm_fdm.py --backend fdm --headless --json

run-py-layer-hole:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag examples/py_layer_hole_relax_150nm.py

run-py-layer-hole-headless:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag examples/py_layer_hole_relax_150nm.py --headless --json

run-nanoflower:
    just ensure-python
    just build fullmag-dev
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag --dev examples/nanoflower_fem.py

run-nanoflower-static:
    just ensure-python
    just build fullmag
    just build-static-control-room
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag examples/nanoflower_fem.py

run-nanoflower-interactive:
    just ensure-python
    just build fullmag-dev
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag --dev -i examples/nanoflower_fem.py

run-stno-interactive fem_execution="cpu":
    bash -euo pipefail -c 'mode="{{fem_execution}}"; case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; 1|true|TRUE|on|ON|yes|YES|y|Y) echo "run-stno-interactive argument selects FEM execution mode, not build cpu_only; use cpu or gpu." >&2; exit 2 ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; just run-stno-interactive-managed "$mode"'

run-arch-waveguide-interactive fem_execution="script":
    bash -euo pipefail -c 'mode="{{fem_execution}}"; case "$mode" in script|SCRIPT|auto|AUTO) mode="script" ;; 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; 1|true|TRUE|on|ON|yes|YES|y|Y) echo "run-arch-waveguide-interactive argument selects FEM execution mode, not build cpu_only; use script, cpu, or gpu." >&2; exit 2 ;; *) echo "unsupported FEM execution mode: $mode (expected script, cpu, or gpu)" >&2; exit 2 ;; esac; just run-arch-waveguide-interactive-managed "$mode"'

# Run arch waveguide interactive with the new v2 control room (apps/control-room).
# Starts the v2 Next.js dev server on :3100, then launches the simulation against it.
run-arch-waveguide-interactive-v2 fem_execution="script":
    bash -euo pipefail -c '\
      mode="{{fem_execution}}"; \
      api_url="http://localhost:8081"; \
      web_port="$(python3 scripts/control_room_port.py pick 0.0.0.0 3100 3101 3102 3103 3006 3007 3008 3009 3010)"; \
      web_public_host="${FULLMAG_WEB_HOST:-}"; \
      if [ -z "$web_public_host" ] && { [ -n "${WSL_DISTRO_NAME:-}" ] || [ -n "${WSL_INTEROP:-}" ]; }; then web_public_host="$(hostname -I 2>/dev/null | awk "{ for (i = 1; i <= NF; i++) if (\$i !~ /:/) { print \$i; exit } }")"; fi; \
      if [ -z "$web_public_host" ]; then web_public_host="localhost"; fi; \
      browser_api_url="http://${web_public_host}:8081"; \
      web_url="http://${web_public_host}:${web_port}"; \
      case "$mode" in \
        script|SCRIPT|auto|AUTO) mode="script" ;; \
        0|cpu|CPU) mode="cpu" ;; \
        gpu|GPU) mode="gpu" ;; \
        1|true|TRUE|on|ON|yes|YES|y|Y) echo "run-arch-waveguide-interactive-v2 selects FEM execution mode; use script, cpu, or gpu." >&2; exit 2 ;; \
        *) echo "unsupported FEM execution mode: $mode (expected script, cpu, or gpu)" >&2; exit 2 ;; \
      esac; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      echo "Freeing ports ${web_port} and 8081 ..." >&2; \
      fuser -k "${web_port}/tcp" 2>/dev/null || true; \
      fuser -k 8081/tcp 2>/dev/null || true; \
      pkill -9 -f "fullmag-fem-gpu-bi[n]" >/dev/null 2>&1 || true; \
      pkill -9 -f "fullmag-ap[i]" >/dev/null 2>&1 || true; \
      pkill -9 -f "helper.p[y]" >/dev/null 2>&1 || true; \
      rm -rf apps/control-room/.next/dev; \
      mkdir -p .fullmag/logs; \
      echo "Starting v2 control room on :${web_port} ..." >&2; \
      NEXT_PUBLIC_CONTROL_ROOM_API_BASE_URL="$browser_api_url" \
      NEXT_PUBLIC_RUNTIME_HTTP_BASE="$browser_api_url" \
      NEXT_PUBLIC_API_URL="$browser_api_url" \
      NEXT_PUBLIC_FULLMAG_API_URL="$browser_api_url" \
      FULLMAG_API_URL="$api_url" \
      FULLMAG_API_PROXY_TARGET="$api_url" \
      FULLMAG_WEB_PUBLIC_HOST="$web_public_host" \
      $PNPM_CMD --dir apps/control-room dev --hostname 0.0.0.0 --port "$web_port" \
        >.fullmag/logs/control-room-v2.log 2>&1 & \
      printf "%s\n" "$web_url" > .fullmag/control-room-url.txt; \
      printf "%s\n" "$web_url" > .fullmag/control-room-v2-url.txt; \
      printf "dev\n" > .fullmag/control-room-mode.txt; \
      echo "Waiting for v2 frontend (/workspace) on :${web_port} (up to 120s) ..." >&2; \
      for i in $(seq 1 600); do \
        curl -fsS "http://localhost:${web_port}/workspace" >/dev/null 2>&1 && break; \
        sleep 0.2; \
      done; \
      if ! curl -fsS "http://localhost:${web_port}/workspace" >/dev/null 2>&1; then \
        echo "v2 frontend did not become ready on :${web_port}" >&2; \
        echo "Log: $(pwd)/.fullmag/logs/control-room-v2.log" >&2; \
        exit 1; \
      fi; \
      echo "v2 frontend ready on ${web_url}/workspace - launching simulation ..." >&2; \
      physical_cores=$(lscpu -p=CORE 2>/dev/null | grep "^[0-9]" | sort -u | wc -l || echo ""); \
      cpu_threads="${physical_cores:-auto}"; \
      if [ -z "$cpu_threads" ] || [ "$cpu_threads" = "0" ]; then cpu_threads="auto"; fi; \
      if [ "$cpu_threads" != "auto" ] && [ "$cpu_threads" -gt 8 ]; then cpu_threads=8; fi; \
      echo "cpu_threads=$cpu_threads (capped at 8 for managed-container memory stability)" >&2; \
      FULLMAG_DISABLE_STATIC_CONTROL_ROOM=1 just run-arch-waveguide-interactive-managed "$mode" "$cpu_threads" "$web_port"'



run-nanoflower-interactive-quadro:
    just ensure-python
    just build fullmag-dev
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag --dev -i examples/nanoflower_fem_quadro.py

# Run nanoflower quadro on the managed GPU runtime (MFEM + CUDA, built via Docker).
# Run `just rebuild-gpu-runtime` if the binary is stale or after source changes.
gpu_runtime_bin := repo_root + "/.fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu"
gpu_runtime_manifest := repo_root + "/.fullmag/runtimes/fem-gpu-host/manifest.json"

validate-fem-gpu-runtime-variant variant:
    variant_root=".fullmag/runtimes/fem-gpu-variants/{{variant}}"; \
      if [ ! -d "$variant_root" ]; then \
        echo "Managed FEM runtime variant is missing: $variant_root" >&2; \
        exit 2; \
      fi; \
      python3 scripts/validate_managed_fem_runtime_bundle.py --runtime-root "$variant_root"

select-fem-gpu-runtime-variant variant:
    just validate-fem-gpu-runtime-variant "{{variant}}"
    active=".fullmag/runtimes/fem-gpu-host"; \
      if [ -e "$active" ] && [ ! -L "$active" ]; then \
        echo "Refusing to replace non-symlink managed FEM runtime: $active" >&2; \
        exit 2; \
      fi; \
      next=".fullmag/runtimes/.fem-gpu-host.next.$$"; \
      ln -sfn "fem-gpu-variants/{{variant}}" "$next"; \
      mv -Tf "$next" "$active"
    python3 scripts/validate_managed_fem_runtime_bundle.py --runtime-root .fullmag/runtimes/fem-gpu-host

restore-fem-gpu-runtime-variant variant:
    just select-fem-gpu-runtime-variant "{{variant}}"

build-fem-gpu-task6-runner-harness candidate_variant:
    bash scripts/build_managed_fem_gpu_runner_harness.sh "{{candidate_variant}}"

benchmark-fem-gpu-runtime-architecture-ab baseline_variant candidate_variant runner output_dir:
    python3 scripts/analysis/benchmark_fem_gpu_runtime_architectures.py \
      --baseline-variant "{{baseline_variant}}" \
      --candidate-variant "{{candidate_variant}}" \
      --runner "{{runner}}" \
      --output-dir "{{output_dir}}"

migrate-active-fem-gpu-runtime-to-variant exact_copy_variant selected_variant:
    active=".fullmag/runtimes/fem-gpu-host"; \
      exact_copy=".fullmag/runtimes/fem-gpu-variants/{{exact_copy_variant}}"; \
      selected=".fullmag/runtimes/fem-gpu-variants/{{selected_variant}}"; \
      if [ ! -d "$active" ] || [ -L "$active" ]; then \
        echo "Active managed FEM runtime must be a directory for one-time migration: $active" >&2; \
        exit 2; \
      fi; \
      if [ ! -d "$exact_copy" ]; then \
        echo "Exact preserved FEM runtime copy is missing: $exact_copy" >&2; \
        exit 2; \
      fi; \
      python3 scripts/validate_managed_fem_runtime_bundle.py --runtime-root "$active" --compare-exact "$exact_copy"; \
      just validate-fem-gpu-runtime-variant "{{selected_variant}}"; \
      backup="${active}.directory-backup.$(date -u +%Y%m%dT%H%M%SZ)"; \
      if [ -e "$backup" ]; then \
        echo "Migration backup already exists: $backup" >&2; \
        exit 2; \
      fi; \
      mv "$active" "$backup"; \
      next=".fullmag/runtimes/.fem-gpu-host.next.$$"; \
      ln -sfn "fem-gpu-variants/{{selected_variant}}" "$next"; \
      if ! mv -Tf "$next" "$active" || ! python3 scripts/validate_managed_fem_runtime_bundle.py --runtime-root "$active"; then \
        if [ -L "$active" ]; then mv "$active" "${active}.failed-symlink.$$"; fi; \
        mv "$backup" "$active"; \
        exit 2; \
      fi; \
      echo "Preserved original active runtime directory at: $backup"

restore-active-fem-gpu-runtime-directory-backup backup_name:
    active=".fullmag/runtimes/fem-gpu-host"; \
      backup=".fullmag/runtimes/{{backup_name}}"; \
      if [ ! -L "$active" ]; then \
        echo "Active managed FEM runtime must be a symlink before directory restore: $active" >&2; \
        exit 2; \
      fi; \
      if [ ! -d "$backup" ] || [ -L "$backup" ]; then \
        echo "Managed FEM runtime directory backup is missing: $backup" >&2; \
        exit 2; \
      fi; \
      previous_link="${active}.variant-link-backup.$(date -u +%Y%m%dT%H%M%SZ)"; \
      mv "$active" "$previous_link"; \
      mv "$backup" "$active"; \
      test -x "$active/bin/fullmag-fem-gpu"; \
      test -f "$active/manifest.json"; \
      echo "Preserved previous active variant symlink at: $previous_link"

run-nanoflower-interactive-quadro-gpu:
    just ensure-python
    just build fullmag-dev
    FULLMAG_PYTHON="{{repo_python}}" '{{gpu_runtime_bin}}' --dev -i examples/nanoflower_fem_quadro.py

ensure-managed-fem-runtime:
    bash -euo pipefail -c '\
      source scripts/lib/managed_fem_build_policy.sh; \
      resolve_managed_fem_build_policy; \
      runtime_copy_helper="{{repo_root}}/scripts/lib/runtime_bundle_copy.sh"; \
      test -f "$runtime_copy_helper" || { echo "managed FEM runtime copy helper is missing: $runtime_copy_helper" >&2; exit 2; }; \
      identity_file="$(mktemp "${TMPDIR:-/tmp}/fullmag-current-source.XXXXXXXXXX.json")"; \
      trap '\''rm -f -- "$identity_file"'\'' EXIT; \
      python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --output "$identity_file"; \
      git_commit="$(python3 -c '\''import json,sys; print(json.load(open(sys.argv[1]))["head_commit_full"])'\'' "$identity_file")"; \
      worktree_state="$(python3 -c '\''import json,sys; print("dirty" if json.load(open(sys.argv[1]))["source_snapshot_dirty"] else "clean")'\'' "$identity_file")"; \
      source_snapshot="$(python3 -c '\''import json,sys; print(json.load(open(sys.argv[1]))["source_snapshot_sha256"])'\'' "$identity_file")"; \
      runtime_rebuilt=0; \
      runtime_reused_for_non_runtime_changes=0; \
      validate_current() { \
        python3 scripts/validate_managed_fem_runtime_bundle.py \
          --runtime-root .fullmag/runtimes/fem-gpu-host \
          --allow-active-alias \
          --require-git-commit "$git_commit" \
          --require-worktree-state "$worktree_state" \
          --require-source-snapshot-sha256 "$source_snapshot"; \
      }; \
      if [ ! -x "{{gpu_runtime_bin}}" ] || [ ! -f "{{gpu_runtime_manifest}}" ]; then \
        echo "Managed FEM runtime bundle is missing or incomplete; restoring the persistent build first." >&2; \
        bash scripts/restore_persistent_fem_runtime.sh || true; \
      fi; \
      if ! validate_current >/dev/null 2>&1; then \
        echo "Managed FEM runtime bundle is invalid; restoring the persistent build first. Exact source mismatch will rebuild." >&2; \
        bash scripts/restore_persistent_fem_runtime.sh >/dev/null 2>&1 || true; \
        if ! validate_current >/dev/null 2>&1; then \
          if python3 scripts/runtime_source_change_policy.py \
              --repo-root "{{repo_root}}" \
              --runtime-root .fullmag/runtimes/fem-gpu-host \
              --identity "$identity_file"; then \
            echo "Managed FEM runtime source differs only in documentation, CI, tests, or packaging helpers; reusing the validated binary." >&2; \
            python3 scripts/validate_managed_fem_runtime_bundle.py \
              --runtime-root .fullmag/runtimes/fem-gpu-host \
              --allow-active-alias; \
            runtime_reused_for_non_runtime_changes=1; \
          else \
            FULLMAG_ALLOW_DIRTY_RUNTIME_EXPORT=1 FULLMAG_FEM_RUNTIME_REUSE_BUILD="$FULLMAG_FEM_RUNTIME_REUSE_BUILD" just rebuild-fem-runtime; \
            runtime_rebuilt=1; \
          fi; \
        fi; \
      fi; \
      if [ ! -x "{{gpu_runtime_bin}}" ] || [ ! -f "{{gpu_runtime_manifest}}" ]; then \
        echo "Managed FEM runtime rebuild did not produce {{gpu_runtime_bin}} and {{gpu_runtime_manifest}}" >&2; \
        exit 2; \
      fi; \
      python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --compare "$identity_file" --allow-source-drift; \
      if [ "${FULLMAG_RUNTIME_PRUNE:-0}" = "1" ]; then \
        bash scripts/prune_managed_fem_runtimes.sh; \
      fi; \
      if [ "$runtime_rebuilt" = "1" ] || [ "$runtime_reused_for_non_runtime_changes" = "1" ]; then \
        python3 scripts/validate_managed_fem_runtime_bundle.py \
          --runtime-root .fullmag/runtimes/fem-gpu-host \
          --allow-active-alias; \
      else \
        validate_current; \
      fi'

# Cleanup is deliberately separate from ensure/build.  The default invocation
# only prints candidates; pass apply=1 after reviewing that dry-run to remove
# old generations.  Active and in-use variants remain protected by the pruner.
prune-managed-fem-runtimes apply="0" keep_per_family="2":
    case "{{apply}}" in 0|1) ;; *) echo "apply must be 0 or 1" >&2; exit 2 ;; esac; \
    FULLMAG_RUNTIME_KEEP_PER_FAMILY="{{keep_per_family}}" FULLMAG_RUNTIME_DRY_RUN=1 \
      bash scripts/prune_managed_fem_runtimes.sh; \
    if [ "{{apply}}" = "1" ]; then \
      FULLMAG_RUNTIME_KEEP_PER_FAMILY="{{keep_per_family}}" FULLMAG_RUNTIME_DRY_RUN=0 \
        bash scripts/prune_managed_fem_runtimes.sh; \
    fi

verify-managed-fem-runtime-source-provenance:
    tmp_provenance="$(mktemp "${TMPDIR:-/tmp}/fullmag-fem-runtime-source-provenance.XXXXXXXXXX.json")"; trap 'rm -f -- "$tmp_provenance"' EXIT; \
    python3 scripts/hash_managed_fem_runtime_sources.py --repo-root . --source-input-manifest scripts/managed_fem_runtime_source_inputs.v1.txt --output "$tmp_provenance"; \
    python3 -c 'import json, sys; from pathlib import Path; expected=json.loads(Path(sys.argv[1]).read_text())["source_provenance"]; actual=json.loads(Path(".fullmag/runtimes/fem-gpu-host/manifest.json").read_text()).get("source_provenance"); assert actual == expected, "managed FEM runtime source provenance differs; run: just rebuild-fem-runtime"' "$tmp_provenance"; \
    python3 scripts/validate_managed_fem_runtime_bundle.py --runtime-root .fullmag/runtimes/fem-gpu-host --allow-active-alias

inspect-managed-fem-frequency-domain-deps:
    just ensure-managed-fem-runtime
    docker compose --profile fem-gpu run --rm -T \
      fem-gpu bash -lc 'printf "PETSc version: "; pkg-config --modversion PETSc; printf "SLEPc version: "; pkg-config --modversion SLEPc; printf "PETSc pkg-config dir: "; pkg-config --variable=pcfiledir PETSc; printf "SLEPc pkg-config dir: "; pkg-config --variable=pcfiledir SLEPc'
    python3 -c 'import json; from pathlib import Path; manifest = json.loads(Path(".fullmag/runtimes/fem-gpu-host/manifest.json").read_text()); deps = manifest.get("frequency_domain_dependencies", {}); print("Manifest modal_eigen_native_cpu_slepc_available: " + str(deps.get("modal_eigen_native_cpu_slepc_available"))); print("Manifest PETSc version: " + deps.get("petsc_version", "")); print("Manifest SLEPc version: " + deps.get("slepc_version", "")); print("Manifest PETSc pkg-config dir: " + deps.get("petsc_pkgconfig_dir", "")); print("Manifest SLEPc pkg-config dir: " + deps.get("slepc_pkgconfig_dir", "")); print("Manifest exported runtime library paths:"); [print("  " + path) for path in deps.get("exported_runtime_library_paths", [])]; print("Manifest exported CMake module paths:"); [print("  " + path) for path in deps.get("exported_cmake_module_paths", [])]'

run-stno-interactive-managed fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    if [ "{{cpu_threads}}" = "auto" ]; then \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION="{{fem_execution}}" FULLMAG_CPU_THREADS=auto '{{gpu_runtime_bin}}' --dev -i examples/stno_vortex_mtj_workflow.py; \
    else \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION="{{fem_execution}}" FULLMAG_CPU_THREADS="{{cpu_threads}}" '{{gpu_runtime_bin}}' --dev -i examples/stno_vortex_mtj_workflow.py; \
    fi

run-arch-waveguide-interactive-managed fem_execution="script" cpu_threads="auto" web_port="":
    just ensure-python
    just ensure-managed-fem-runtime
    web_port_arg=""; \
    if [ -n "{{web_port}}" ]; then web_port_arg="--web-port {{web_port}}"; fi; \
    mode="{{fem_execution}}"; \
    case "$mode" in script|SCRIPT|auto|AUTO) mode="script" ;; 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected script, cpu, or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    if [ "$mode" = "script" ]; then \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_CPU_THREADS="$cpu_threads_env" '{{gpu_runtime_bin}}' --dev $web_port_arg -i examples/arch_waveguide_relax_50nm.py; \
    else \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION="$mode" FULLMAG_CPU_THREADS="$cpu_threads_env" '{{gpu_runtime_bin}}' --dev $web_port_arg -i examples/arch_waveguide_relax_50nm.py; \
    fi

run-nanoflower-quadro-gpu-headless:
    just ensure-python
    just build fullmag-dev
    FULLMAG_PYTHON="{{repo_python}}" '{{gpu_runtime_bin}}' --dev examples/nanoflower_fem_quadro.py --headless

run-arch-waveguide-headless:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag examples/arch_waveguide_relax_50nm.py --headless --json

run-arch-waveguide-managed-headless fem_execution="script" cpu_threads="auto":
    just ensure-python
    if [ ! -x '{{gpu_runtime_bin}}' ]; then \
        echo "Managed FEM runtime bundle is missing (used for both FEM CPU and FEM GPU)." >&2; \
        echo "Run: just rebuild-fem-runtime" >&2; \
        exit 2; \
    fi
    mode="{{fem_execution}}"; \
    case "$mode" in script|SCRIPT|auto|AUTO) mode="script" ;; 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected script, cpu, or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    if [ "$mode" = "script" ]; then \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_CPU_THREADS="$cpu_threads_env" '{{gpu_runtime_bin}}' --dev examples/arch_waveguide_relax_50nm.py --headless --json; \
    else \
        FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION="$mode" FULLMAG_CPU_THREADS="$cpu_threads_env" '{{gpu_runtime_bin}}' --dev examples/arch_waveguide_relax_50nm.py --headless --json; \
    fi

run-pylayer-interactive:
    just ensure-python
    just build fullmag-dev
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag --dev -i examples/py_layer_hole_relax_150nm.py

run-permalloy-box-relax fem_execution="gpu":
    just run-permalloy-box-relax-interactive "{{fem_execution}}"

run-permalloy-box-relax-interactive fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' --dev -i examples/permalloy_box_relax_300x1000x10nm.py

run-permalloy-box-relax-headless fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' examples/permalloy_box_relax_300x1000x10nm.py --backend fem --headless --json

run-cofeb-rings-relax fem_execution="gpu":
    just run-cofeb-rings-relax-interactive "{{fem_execution}}"

run-cofeb-rings-relax-interactive fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' --dev -i examples/permalloy_layer_cofeb_rings_relax_300nm.py

run-cofeb-rings-relax-headless fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' examples/permalloy_layer_cofeb_rings_relax_300nm.py --backend fem --headless --json

run-cofeb-rings-relax-diagnostics fem_execution="gpu" cpu_threads="auto" web_port="3192" scenario="viewport-3d" api_port="8194":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      mode="{{fem_execution}}"; \
      case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      report_dir="{{repo_root}}/.fullmag/reports/cofeb-rings-relax-diagnostics"; \
      artifact_root="$report_dir/browser"; \
      app_log="$report_dir/fullmag-interactive.log"; \
      recorder_log="$report_dir/diagnostic-recorder.log"; \
      mkdir -p "$artifact_root"; \
      sim_pid=""; \
      cleanup() { \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then \
          kill "$sim_pid" >/dev/null 2>&1 || true; \
          wait "$sim_pid" >/dev/null 2>&1 || true; \
        fi; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_FDM_EXECUTION=cpu \
      FULLMAG_FEM_EXECUTION="$mode" \
      FULLMAG_RELAX_DEVICE="$mode" \
      FULLMAG_API_PORT="{{api_port}}" \
      FULLMAG_CPU_THREADS="$cpu_threads_env" \
      FULLMAG_COFEB_RINGS_MINIMIZE_MAX_STEPS="${FULLMAG_COFEB_RINGS_MINIMIZE_MAX_STEPS:-10}" \
      FULLMAG_COFEB_RINGS_RELAX_MAX_STEPS="${FULLMAG_COFEB_RINGS_RELAX_MAX_STEPS:-10}" \
      "{{gpu_runtime_bin}}" --dev --web-port "{{web_port}}" -i examples/permalloy_layer_cofeb_rings_relax_300nm.py \
        > "$app_log" 2>&1 & \
      sim_pid=$!; \
      web_url="http://localhost:{{web_port}}/workspace"; \
      for _ in $(seq 1 600); do \
        curl -fsS "$web_url" >/dev/null 2>&1 && break; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then \
          echo "CoFeB rings simulation exited before control room became ready; see $app_log" >&2; \
          tail -n 120 "$app_log" >&2 || true; \
          exit 1; \
        fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$web_url" >/dev/null 2>&1 || { echo "control room did not become ready at $web_url; see $app_log" >&2; exit 1; }; \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_API_BASE_URL="http://localhost:{{api_port}}" \
      CONTROL_ROOM_DIAGNOSTICS_SCENARIO="{{scenario}}" \
      CONTROL_ROOM_DIAGNOSTICS_OUTPUT_DIR="$artifact_root" \
      CONTROL_ROOM_DIAGNOSTICS_TIMEOUT_MS="${CONTROL_ROOM_DIAGNOSTICS_TIMEOUT_MS:-180000}" \
      CONTROL_ROOM_DIAGNOSTICS_CANVAS_TIMEOUT_MS="${CONTROL_ROOM_DIAGNOSTICS_CANVAS_TIMEOUT_MS:-180000}" \
      $PNPM_CMD --dir apps/control-room diagnostics:record | tee "$recorder_log"; \
      artifact_dir="$(sed -n "s/^Diagnostic artifact: //p" "$recorder_log" | tail -n 1)"; \
      if [ -z "$artifact_dir" ] || [ ! -f "$artifact_dir/summary.json" ]; then \
        echo "diagnostic recorder did not produce a readable artifact; see $recorder_log" >&2; \
        exit 1; \
      fi; \
      stages_url="${web_url%/workspace}/v2/sessions/current/simulation/stages/execution"; \
      stages_terminal=false; \
      for _ in $(seq 1 600); do \
        stage_json="$(curl -fsS "$stages_url" 2>/dev/null || true)"; \
        if [ -n "$stage_json" ] && node -e '\''const x=JSON.parse(process.argv[1]); const s=x.stages??[]; process.exit(s.length>0&&s.every(v=>["completed","failed","cancelled","rejected","skipped"].includes(v.status))?0:1)'\'' "$stage_json"; then stages_terminal=true; break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then break; fi; \
        sleep 0.5; \
      done; \
      if [ "$stages_terminal" != true ]; then \
        echo "CoFeB rings published stages did not reach terminal state; see $app_log" >&2; \
        tail -n 120 "$app_log" >&2 || true; \
        exit 1; \
      fi; \
      printf "\nCoFeB rings diagnostic logs:\n"; \
      printf "  fullmag: %s\n" "$app_log"; \
      printf "  recorder: %s\n" "$recorder_log"; \
      printf "  artifact: %s\n" "$artifact_dir"; \
      node -e '\''const fs=require("fs"); const dir=process.argv[1]; const summary=JSON.parse(fs.readFileSync(`${dir}/summary.json`,"utf8")); const report=fs.readFileSync(`${dir}/suspect-report.md`,"utf8").split("\n").slice(0,28).join("\n"); console.log(`  records: ${summary.recordCount}, warnings: ${summary.warningCount}, critical: ${summary.criticalCount}, dropped: ${summary.droppedCount}`); console.log(report);'\'' "$artifact_dir"'

run-cofeb-rings-relax-mixed-target-smoke fem_execution="gpu" cpu_threads="auto" web_port="3193" api_port="8195":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      mode="{{fem_execution}}"; \
      case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      report_dir="{{repo_root}}/.fullmag/reports/cofeb-rings-relax-mixed-target-smoke"; \
      app_log="$report_dir/fullmag-interactive.log"; \
      smoke_log="$report_dir/mixed-target-smoke.log"; \
      mkdir -p "$report_dir"; \
      sim_pid=""; \
      cleanup() { \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then \
          kill "$sim_pid" >/dev/null 2>&1 || true; \
          wait "$sim_pid" >/dev/null 2>&1 || true; \
        fi; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_FDM_EXECUTION=cpu \
      FULLMAG_FEM_EXECUTION="$mode" \
      FULLMAG_RELAX_DEVICE="$mode" \
      FULLMAG_API_PORT="{{api_port}}" \
      FULLMAG_CPU_THREADS="$cpu_threads_env" \
      FULLMAG_COFEB_RINGS_MINIMIZE_MAX_STEPS="${FULLMAG_COFEB_RINGS_MINIMIZE_MAX_STEPS:-10}" \
      FULLMAG_COFEB_RINGS_RELAX_MAX_STEPS="${FULLMAG_COFEB_RINGS_RELAX_MAX_STEPS:-10}" \
      "{{gpu_runtime_bin}}" --dev --web-port "{{web_port}}" -i examples/permalloy_layer_cofeb_rings_relax_300nm.py \
        > "$app_log" 2>&1 & \
      sim_pid=$!; \
      web_url="http://localhost:{{web_port}}/workspace"; \
      api_url="http://localhost:{{api_port}}"; \
      for _ in $(seq 1 600); do \
        curl -fsS "$web_url" >/dev/null 2>&1 && break; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then \
          echo "CoFeB rings simulation exited before control room became ready; see $app_log" >&2; \
          tail -n 120 "$app_log" >&2 || true; \
          exit 1; \
        fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$web_url" >/dev/null 2>&1 || { echo "control room did not become ready at $web_url; see $app_log" >&2; exit 1; }; \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_MIXED_TARGET_SMOKE_TIMEOUT_MS="${CONTROL_ROOM_MIXED_TARGET_SMOKE_TIMEOUT_MS:-600000}" \
      $PNPM_CMD --dir apps/control-room smoke:viewport-3d-mixed-targets | tee "$smoke_log"; \
      printf "\nCoFeB rings mixed-target smoke logs:\n"; \
      printf "  fullmag: %s\n" "$app_log"; \
      printf "  smoke: %s\n" "$smoke_log"'

_run-viewport-3d-browser-smoke fixture smoke_script report_name smoke_log_name smoke_label max_steps_env max_steps_default smoke_timeout_env smoke_timeout_default fem_execution="gpu" cpu_threads="auto" web_port="3193" api_port="8193":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      mode="{{fem_execution}}"; \
      case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
      api_url="http://localhost:{{api_port}}"; \
      max_steps="$(printenv "{{max_steps_env}}" || true)"; \
      if [ -z "$max_steps" ]; then max_steps="{{max_steps_default}}"; fi; \
      smoke_timeout="$(printenv "{{smoke_timeout_env}}" || true)"; \
      if [ -z "$smoke_timeout" ]; then smoke_timeout="{{smoke_timeout_default}}"; fi; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      report_dir="{{repo_root}}/.fullmag/reports/{{report_name}}"; \
      app_log="$report_dir/fullmag-interactive.log"; \
      smoke_log="$report_dir/{{smoke_log_name}}"; \
      mkdir -p "$report_dir"; \
      sim_pid=""; \
      cleanup() { \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then \
          kill "$sim_pid" >/dev/null 2>&1 || true; \
          wait "$sim_pid" >/dev/null 2>&1 || true; \
        fi; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_FDM_EXECUTION=cpu \
      FULLMAG_FEM_EXECUTION="$mode" \
      FULLMAG_RELAX_DEVICE="$mode" \
      FULLMAG_CPU_THREADS="$cpu_threads_env" \
      FULLMAG_API_PORT="{{api_port}}" \
      {{max_steps_env}}="$max_steps" \
      "{{gpu_runtime_bin}}" --dev --web-port "{{web_port}}" -i "{{fixture}}" \
        > "$app_log" 2>&1 & \
      sim_pid=$!; \
      web_url="http://localhost:{{web_port}}/workspace"; \
      for _ in $(seq 1 600); do \
        curl -fsS "$web_url" >/dev/null 2>&1 && break; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then \
          echo "{{smoke_label}} fixture exited before control room became ready; see $app_log" >&2; \
          tail -n 120 "$app_log" >&2 || true; \
          exit 1; \
        fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$web_url" >/dev/null 2>&1 || { echo "control room did not become ready at $web_url; see $app_log" >&2; exit 1; }; \
      if ! kill -0 "$sim_pid" >/dev/null 2>&1; then \
        echo "Viewport 3D mixed-target fixture exited before smoke started; see $app_log" >&2; \
        tail -n 120 "$app_log" >&2 || true; \
        exit 1; \
      fi; \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_URL="$web_url" \
      {{smoke_timeout_env}}="$smoke_timeout" \
      $PNPM_CMD --dir apps/control-room "{{smoke_script}}" | tee "$smoke_log"; \
      printf "\n{{smoke_label}} logs:\n"; \
      printf "  fullmag: %s\n" "$app_log"; \
      printf "  smoke: %s\n" "$smoke_log"'

run-viewport-3d-mixed-target-smoke fem_execution="gpu" cpu_threads="auto" web_port="3193" api_port="8193":
    just _run-viewport-3d-browser-smoke "examples/viewport_3d_mixed_targets_smoke.py" "smoke:viewport-3d-mixed-targets" "viewport-3d-mixed-target-smoke" "mixed-target-smoke.log" "Viewport 3D mixed-target smoke" "FULLMAG_VIEWPORT3D_MIXED_TARGET_MAX_STEPS" "2000" "CONTROL_ROOM_MIXED_TARGET_SMOKE_TIMEOUT_MS" "180000" "{{fem_execution}}" "{{cpu_threads}}" "{{web_port}}" "{{api_port}}"

run-viewport-3d-mixed-topology-smoke fem_execution="gpu" cpu_threads="auto" web_port="3195" api_port="8196":
    just _run-viewport-3d-browser-smoke "examples/viewport_3d_mixed_topology_smoke.py" "smoke:viewport-3d-mixed-topology" "viewport-3d-mixed-topology-smoke" "mixed-topology-smoke.log" "Viewport 3D mixed-topology smoke" "FULLMAG_VIEWPORT3D_MIXED_TOPOLOGY_MAX_STEPS" "50" "CONTROL_ROOM_MIXED_TOPOLOGY_SMOKE_TIMEOUT_MS" "180000" "{{fem_execution}}" "{{cpu_threads}}" "{{web_port}}" "{{api_port}}"

run-viewport-2d-planar-monitor-smoke backend="fdm" device="cpu" web_port="3194" api_port="8194" qualification_profile="base":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      backend="{{backend}}"; \
      device="{{device}}"; \
      qualification_profile="{{qualification_profile}}"; \
      case "$backend" in fdm|fem) ;; *) echo "unsupported backend: $backend (expected fdm or fem)" >&2; exit 2 ;; esac; \
      case "$device" in cpu|gpu) ;; *) echo "unsupported device: $device (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      if [ "$backend" = "fdm" ] && [ "$device" != "cpu" ]; then echo "the managed FDM planar smoke currently qualifies cpu only" >&2; exit 2; fi; \
      case "$qualification_profile" in base|mesh-refined) ;; *) echo "unsupported qualification profile: $qualification_profile" >&2; exit 2 ;; esac; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      fixture="examples/viewport_2d_planar_monitor_${backend}_smoke.py"; \
      report_dir="{{repo_root}}/.fullmag/reports/viewport-2d-planar-monitor-smoke/${backend}-${device}"; \
      browser_dir="$report_dir/browser"; \
      runtime_log="$report_dir/runtime.log"; \
      browser_log="$report_dir/browser.log"; \
      preflight_report="$report_dir/preflight.json"; \
      if [ "$qualification_profile" = "base" ]; then science_report="$report_dir/science-report.json"; else science_report="$report_dir/refinement-peer-science-report.json"; fi; \
      mkdir -p "$browser_dir"; \
      if [ "$backend" = "fdm" ]; then \
        PYTHONPATH="{{repo_root}}/packages/fullmag-py/src:{{repo_root}}" \
        "{{repo_python}}" scripts/analysis/validate_viewport_2d_fdm_preflight.py \
          --fixture "$fixture" --fullmag-bin "{{gpu_runtime_bin}}" \
          --qualification-profile "$qualification_profile" --device "$device" \
          --output "$preflight_report"; \
      fi; \
      sim_pid=""; \
      cleanup() { \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then \
          kill "$sim_pid" >/dev/null 2>&1 || true; \
          wait "$sim_pid" >/dev/null 2>&1 || true; \
        fi; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_PLANAR_DEVICE="$device" \
      FULLMAG_PLANAR_QUALIFICATION_PROFILE="$qualification_profile" \
      FULLMAG_FDM_EXECUTION="$device" \
      FULLMAG_FEM_EXECUTION="$device" \
      FULLMAG_RELAX_DEVICE="$device" \
      FULLMAG_API_PORT="{{api_port}}" \
      NEXT_PUBLIC_AUDIT_BUILD=1 \
      "{{gpu_runtime_bin}}" --dev --web-port "{{web_port}}" -i "$fixture" \
        > "$runtime_log" 2>&1 & \
      sim_pid=$!; \
      api_url="http://localhost:{{api_port}}"; \
      web_url="http://localhost:{{web_port}}/workspace"; \
      for _ in $(seq 1 600); do \
        if curl -fsS "$api_url/v2/sessions/current/model/planar-monitors" >/dev/null 2>&1 && curl -fsS "$web_url" >/dev/null 2>&1; then break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then \
          echo "planar fixture exited before API/workspace became ready; see $runtime_log" >&2; \
          tail -n 120 "$runtime_log" >&2 || true; \
          exit 1; \
        fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$api_url/v2/sessions/current/model/planar-monitors" >/dev/null || { echo "planar API did not become ready; see $runtime_log" >&2; exit 1; }; \
      science_status=0; \
      "{{repo_python}}" scripts/analysis/validate_planar_monitor_sampling.py \
        --api-base "$api_url" --backend "$backend" --device "$device" --output "$science_report" --qualification-profile "$qualification_profile" \
        || science_status=$?; \
      browser_status=0; \
      if [ "$qualification_profile" = "base" ]; then \
        CONTROL_ROOM_API_BASE_URL="$api_url" \
        CONTROL_ROOM_URL="$web_url" \
        CONTROL_ROOM_PLANAR_BACKEND="$backend" \
        CONTROL_ROOM_PLANAR_OUTPUT_DIR="$browser_dir" \
        $PNPM_CMD --dir apps/control-room smoke:viewport-2d | tee "$browser_log" \
          || browser_status=$?; \
      fi; \
      aggregate_status=0; \
      "{{repo_python}}" scripts/analysis/validate_planar_monitor_sampling.py \
        --aggregate-report-root "$(dirname "$report_dir")" \
        || aggregate_status=$?; \
      printf "\nViewport 2D planar-monitor reports:\n"; \
      printf "  runtime: %s\n" "$runtime_log"; \
      if [ "$backend" = "fdm" ]; then printf "  preflight: %s\n" "$preflight_report"; fi; \
      printf "  browser: %s\n" "$browser_log"; \
      printf "  science: %s\n" "$science_report"; \
      printf "  aggregate: %s\n" "$(dirname "$report_dir")/aggregate-report.json"; \
      if [ "$qualification_profile" = "mesh-refined" ]; then aggregate_status=0; fi; \
      if [ "$science_status" -ne 0 ] || [ "$browser_status" -ne 0 ] || [ "$aggregate_status" -ne 0 ]; then \
        echo "viewport 2D qualification blocked: science=$science_status browser=$browser_status aggregate=$aggregate_status" >&2; \
        exit 1; \
      fi'

run-viewport-2d-planar-monitor-refinement-peer backend="fdm" device="cpu" web_port="3194" api_port="8194":
    just run-viewport-2d-planar-monitor-smoke "{{backend}}" "{{device}}" "{{web_port}}" "{{api_port}}" mesh-refined

run-viewport-2d-default-slice-smoke backend="fdm" device="cpu" web_port="3196" api_port="8196":
    just ensure-python
    just ensure-managed-fem-runtime
    bash -euo pipefail -c '\
      backend="{{backend}}"; \
      device="{{device}}"; \
      case "$backend" in fdm|fem) ;; *) echo "unsupported backend: $backend (expected fdm or fem)" >&2; exit 2 ;; esac; \
      case "$device" in cpu|gpu) ;; *) echo "unsupported device: $device (expected cpu or gpu)" >&2; exit 2 ;; esac; \
      if [ "$backend" = "fdm" ] && [ "$device" = "gpu" ]; then echo "FDM GPU default-slice lane is not qualified; run the explicit managed FDM GPU gate first" >&2; exit 2; fi; \
      if command -v pnpm >/dev/null 2>&1; then PNPM_CMD=pnpm; \
      elif command -v corepack >/dev/null 2>&1; then PNPM_CMD="corepack pnpm"; \
      else echo "pnpm or corepack not found on PATH" >&2; exit 127; fi; \
      fixture="examples/viewport_2d_default_slice_${backend}_smoke.py"; \
      report_dir="{{repo_root}}/.fullmag/reports/viewport-2d-default-slice-smoke/${backend}-${device}"; \
      runtime_log="$report_dir/runtime.log"; \
      science_report="$report_dir/science-report.json"; \
      browser_dir="$report_dir/browser"; \
      browser_log="$report_dir/browser.log"; \
      mkdir -p "$report_dir" "$browser_dir"; \
      sim_pid=""; \
      cleanup() { \
        status=$?; \
        if [ -n "$sim_pid" ] && kill -0 "$sim_pid" >/dev/null 2>&1; then kill "$sim_pid" >/dev/null 2>&1 || true; wait "$sim_pid" >/dev/null 2>&1 || true; fi; \
        exit "$status"; \
      }; \
      trap cleanup EXIT INT TERM; \
      FULLMAG_PYTHON="{{repo_python}}" \
      FULLMAG_PLANAR_DEVICE="$device" \
      FULLMAG_FDM_EXECUTION="$device" \
      FULLMAG_FEM_EXECUTION="$device" \
      FULLMAG_RELAX_DEVICE="$device" \
      FULLMAG_API_PORT="{{api_port}}" \
      NEXT_PUBLIC_AUDIT_BUILD=1 \
      "{{gpu_runtime_bin}}" --dev --web-port "{{web_port}}" -i "$fixture" \
        > "$runtime_log" 2>&1 & \
      sim_pid=$!; \
      api_url="http://localhost:{{api_port}}"; \
      web_url="http://localhost:{{web_port}}/workspace"; \
      for _ in $(seq 1 600); do \
        if curl -fsS "$api_url/v2/sessions/current/data/domain/meta" >/dev/null 2>&1 && curl -fsS "$web_url" >/dev/null 2>&1; then break; fi; \
        if ! kill -0 "$sim_pid" >/dev/null 2>&1; then tail -n 120 "$runtime_log" >&2 || true; exit 1; fi; \
        sleep 0.5; \
      done; \
      curl -fsS "$api_url/v2/sessions/current/data/domain/meta" >/dev/null || { echo "default-slice API did not become ready; see $runtime_log" >&2; exit 1; }; \
      science_status=0; \
      "{{repo_python}}" scripts/analysis/validate_planar_monitor_sampling.py \
        --api-base "$api_url" --backend "$backend" --device "$device" --source-kind default \
        --output "$science_report" \
        || science_status=$?; \
      browser_status=0; \
      CONTROL_ROOM_API_BASE_URL="$api_url" \
      CONTROL_ROOM_URL="$web_url" \
      CONTROL_ROOM_PLANAR_BACKEND="$backend" \
      CONTROL_ROOM_PLANAR_SOURCE_KIND="default" \
      CONTROL_ROOM_PLANAR_OUTPUT_DIR="$browser_dir" \
      $PNPM_CMD --dir apps/control-room smoke:viewport-2d | tee "$browser_log" \
        || browser_status=$?; \
      printf "\\nViewport 2D default-slice reports:\\n  runtime: %s\\n  science: %s\\n  browser: %s\\n" "$runtime_log" "$science_report" "$browser_log"; \
      if [ "$science_status" -ne 0 ] || [ "$browser_status" -ne 0 ]; then \
        echo "viewport 2D default-slice qualification blocked: science=$science_status browser=$browser_status" >&2; \
        exit 1; \
      fi'

run-viewport-2d-default-slice-smoke-fdm-cpu:
    just run-viewport-2d-default-slice-smoke fdm cpu

run-viewport-2d-default-slice-smoke-fem-cpu:
    just run-viewport-2d-default-slice-smoke fem cpu

run-viewport-2d-default-slice-smoke-fem-gpu:
    just run-viewport-2d-default-slice-smoke fem gpu

verify-viewport-2d-planar-compact-full-contract:
    mkdir -p .fullmag/reports/viewport-2d-planar-monitor-smoke
    set -o pipefail; docker compose --profile fem-gpu run --rm fem-gpu bash -lc 'cd /workspace && cargo test -p fullmag-api planar_sampling::target_tests::compact_fem_plane_and_slab_match_equivalent_full_carrier -- --exact' 2>&1 | tee .fullmag/reports/viewport-2d-planar-monitor-smoke/compact-full-contract.log
    "{{repo_python}}" scripts/analysis/validate_planar_monitor_sampling.py --verify-compact-full-contract-log .fullmag/reports/viewport-2d-planar-monitor-smoke/compact-full-contract.log --compact-full-contract-output .fullmag/reports/viewport-2d-planar-monitor-smoke/compact-full-contract-report.json

verify-planar-sampling-prism6-contract:
    docker compose --profile fem-gpu run --rm fem-gpu bash -lc 'cd /workspace && cargo test -p fullmag-api prism6 --no-fail-fast && cargo test -p fullmag-api planar_sampling:: --no-fail-fast'

aggregate-viewport-2d-planar-monitor-qualification:
    "{{repo_python}}" scripts/analysis/validate_planar_monitor_sampling.py --aggregate-report-root .fullmag/reports/viewport-2d-planar-monitor-smoke

run-permalloy-skyrmion-relax fem_execution="gpu":
    just run-permalloy-skyrmion-relax-interactive "{{fem_execution}}"

run-permalloy-skyrmion-relax-interactive fem_execution="gpu" cpu_threads="auto" web_port="3100":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' --dev -i examples/permalloy_skyrmion_relax_300x1000x10nm.py --web-port "{{web_port}}"

run-permalloy-skyrmion-relax-headless fem_execution="gpu" cpu_threads="auto":
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ "{{cpu_threads}}" = "auto" ]; then cpu_threads_env=auto; else cpu_threads_env="{{cpu_threads}}"; fi; \
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_CPU_THREADS="$cpu_threads_env" \
    '{{gpu_runtime_bin}}' examples/permalloy_skyrmion_relax_300x1000x10nm.py --backend fem --headless --json

run-nanoflower-headless:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag examples/nanoflower_fem.py --headless --json

run-stdprob1-fem:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag tests/stdprob1_hysteresis_fem.py

run-stdprob1-fem-headless:
    just ensure-python
    just build fullmag
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" fullmag tests/stdprob1_hysteresis_fem.py --headless --json

fem-gpu-headless script:
    docker compose --profile fem-gpu run --rm -e FULLMAG_RELAX_ALGORITHM="${FULLMAG_RELAX_ALGORITHM:-}" -e FULLMAG_RELAX_DEVICE="${FULLMAG_RELAX_DEVICE:-gpu}" -e FULLMAG_RELAX_MAX_STEPS="${FULLMAG_RELAX_MAX_STEPS:-4}" fem-gpu bash -lc '\
      set -euo pipefail; \
      cargo +nightly clean -p fullmag-fdm-demag >/dev/null 2>&1 || true; \
      FULLMAG_USE_MFEM_STACK=ON cargo +nightly build -p fullmag-cli --features "cuda fem-gpu" >${FULLMAG_BUILD_ROOT:-/workspace/.fullmag-build}/fullmag-build.log; \
      FEM_LIB=$(dirname "$(find target/debug/build -path "*fullmag-fem-sys*/out/native-build/backends/fem/libfullmag_fem.so.0" -printf "%T@ %p\n" | sort -nr | head -n1 | cut -d" " -f2-)"); \
      FDM_LIB=$(dirname "$(find target/debug/build -path "*fullmag-fdm-sys*/out/native-build/backends/fdm/libfullmag_fdm.so.0" -printf "%T@ %p\n" | sort -nr | head -n1 | cut -d" " -f2-)"); \
      export LD_LIBRARY_PATH="$FEM_LIB:$FDM_LIB:/opt/fullmag-deps/lib:${LD_LIBRARY_PATH:-}"; \
      export FULLMAG_PYTHON=/usr/bin/python3; \
      FULLMAG_FEM_EXECUTION=gpu FULLMAG_FEM_GPU_INDEX=0 FULLMAG_FDM_GPU_INDEX=0 \
      ./target/debug/fullmag {{script}} --backend fem --headless --json \
    '

fem-managed-headless fem_execution script output_dir="":
    if [ -z "${FULLMAG_PYTHON:-}" ]; then just ensure-python; fi
    just ensure-managed-fem-runtime
    managed_python="${FULLMAG_PYTHON:-{{repo_python}}}"; mode="{{fem_execution}}"; output_dir="{{output_dir}}"; output_args=(); \
    if [ ! -x "$managed_python" ]; then echo "managed FEM Python interpreter is not executable: $managed_python" >&2; exit 2; fi; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    if [ -n "$output_dir" ]; then output_args=(--output-dir "$output_dir" --workspace-root "$output_dir/workspace-history"); fi; \
    FULLMAG_PYTHON="$managed_python" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION="$mode" \
    FULLMAG_RELAX_DEVICE="$mode" \
    FULLMAG_CPU_THREADS=auto \
    '{{gpu_runtime_bin}}' {{script}} --backend fem --headless --json "${output_args[@]}"

fem-sp4-run fem_execution output_dir:
    just ensure-python
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; case "$mode" in cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported SP4 FEM device: $mode" >&2; exit 2 ;; esac; \
    FULLMAG_PYTHON="{{repo_python}}" FULLMAG_FDM_EXECUTION=cpu FULLMAG_FEM_EXECUTION="$mode" FULLMAG_RELAX_DEVICE="$mode" FULLMAG_CPU_THREADS=auto \
    '{{gpu_runtime_bin}}' tests/standard_problems/mumag/sp4/fem/problem.py --backend fem --headless --json --output-dir "{{output_dir}}"

fem-sp4-scenario device script attempt_id build="false" ledger=".fullmag/reports/standard-problems/mumag/sp4/fem/ledger/results.csv":
    bash scripts/run_fem_sp4_scenario.sh "{{device}}" "{{script}}" "{{attempt_id}}" "{{build}}" "{{ledger}}"

verify-fem-standard-problem-4:
    just verify-fem-time-domain-native-contract
    just ensure-managed-fem-runtime
    FULLMAG_SP4_QUALIFYING=1 ./scripts/verify_fem_standard_problem_4.sh

verify-fem-standard-problem-4-smoke:
    just verify-fem-time-domain-native-contract
    just ensure-managed-fem-runtime
    FULLMAG_SP4_QUALIFYING=0 FULLMAG_SP4_DEVICES="cpu gpu" FULLMAG_SP4_RELAX_ALGORITHMS=llg_overdamped FULLMAG_SP4_MESH_LEVELS=coarse FULLMAG_SP4_CASES="case-a case-b" FULLMAG_SP4_AIRBOXES=baseline FULLMAG_SP4_DURATION_S=1e-14 FULLMAG_SP4_RELAX_MAX_STEPS=1 ./scripts/verify_fem_standard_problem_4.sh

verify-fem-sp4-mixed-matrix-smoke:
    just ensure-managed-fem-runtime
    durable_root="${FULLMAG_SP4_MIXED_MATRIX_DURABLE_ROOT:-/mnt/fullmag-zfn2-native}"; \
      report_base="${FULLMAG_SP4_MIXED_MATRIX_REPORT_ROOT:-${durable_root}/reports/fullmag/standard-problems/mumag/sp4/fem/mixed-matrix-smoke}"; \
      source scripts/lib/managed_fem_native_storage.sh; \
      resolve_managed_fem_native_storage; \
      source scripts/lib/managed_fem_runtime_storage.sh; \
      source scripts/lib/managed_fem_report_storage.sh; \
      report_root="$(create_managed_fem_report_run_root "$durable_root" "$report_base" "$FULLMAG_NATIVE_BUILD_IMAGE" "/sys/block")"; \
      echo "mixed SP4 matrix report root: $report_root"; \
      python3 scripts/run_fem_sp4_mixed_matrix.py --durable-root "$durable_root" --report-root "$report_root" --max-steps 1 --evidence-mode one_step_runtime_smoke

verify-fem-sp4-mixed-matrix:
    just ensure-managed-fem-runtime
    durable_root="${FULLMAG_SP4_MIXED_MATRIX_DURABLE_ROOT:-/mnt/fullmag-zfn2-native}"; \
      report_base="${FULLMAG_SP4_MIXED_MATRIX_REPORT_ROOT:-${durable_root}/reports/fullmag/standard-problems/mumag/sp4/fem/mixed-matrix}"; \
      source scripts/lib/managed_fem_native_storage.sh; \
      resolve_managed_fem_native_storage; \
      source scripts/lib/managed_fem_runtime_storage.sh; \
      source scripts/lib/managed_fem_report_storage.sh; \
      report_root="$(create_managed_fem_report_run_root "$durable_root" "$report_base" "$FULLMAG_NATIVE_BUILD_IMAGE" "/sys/block")"; \
      echo "mixed SP4 matrix report root: $report_root"; \
      python3 scripts/run_fem_sp4_mixed_matrix.py --durable-root "$durable_root" --report-root "$report_root"

fem-managed-container-headless fem_execution script:
    just ensure-managed-fem-runtime
    mode="{{fem_execution}}"; \
    case "$mode" in 0|cpu|CPU) mode="cpu" ;; gpu|GPU) mode="gpu" ;; *) echo "unsupported FEM execution mode: $mode (expected cpu or gpu)" >&2; exit 2 ;; esac; \
    docker compose --profile fem-gpu run --rm \
      -e PYTHONPATH=/workspace/packages/fullmag-py/src \
      -e FULLMAG_PYTHON=/usr/bin/python3 \
      -e FULLMAG_FDM_EXECUTION=cpu \
      -e FULLMAG_FEM_EXECUTION="$mode" \
      -e FULLMAG_RELAX_DEVICE="$mode" \
      -e FULLMAG_RELAX_ALGORITHM="${FULLMAG_RELAX_ALGORITHM:-}" \
      -e FULLMAG_RELAX_ENABLE_DEMAG="${FULLMAG_RELAX_ENABLE_DEMAG:-1}" \
      -e FULLMAG_RELAX_MAX_STEPS="${FULLMAG_RELAX_MAX_STEPS:-4}" \
      -e FULLMAG_CPU_THREADS="${FULLMAG_CPU_THREADS:-auto}" \
      fem-gpu bash -lc 'cd /workspace && .fullmag/runtimes/fem-gpu-host/bin/fullmag-fem-gpu {{script}} --backend fem --headless --json'

fem-gpu-py-layer-hole-headless:
    just fem-gpu-headless examples/py_layer_hole_relax_150nm.py

# Rebuild the managed FEM host runtime bundle (MFEM + HYPRE + CUDA-enabled build stack).
# This bundle is used for both FEM CPU and FEM GPU execution paths.
# Required after source changes to fullmag-plan, fullmag-runner, fullmag-fem-sys, or backends/fem.
rebuild-fem-runtime:
    ./scripts/export_fem_gpu_runtime.sh

# Capture the fixed FEM GPU NCG fixture in the managed fem-gpu image. The
# preflight is fail-closed: missing Nsight tools write status=unavailable and
# stop before an instrumented runtime rebuild or a fabricated capture.
capture-fem-gpu-nsight:
    set -eu; \
      mkdir -p .fullmag/reports/task-13-nsight; \
      active=".fullmag/runtimes/fem-gpu-host"; \
      if [ ! -L "$active" ]; then \
        echo "status=unavailable: active managed FEM runtime must be a symlink before capture" >&2; \
        exit 2; \
      fi; \
      prior_target="$(readlink "$active")"; \
      restore_active() { \
        status=$?; \
        trap - EXIT; \
        next=".fullmag/runtimes/.fem-gpu-host.restore.$$"; \
        ln -sfn "$prior_target" "$next"; \
        mv -Tf "$next" "$active"; \
        exit "$status"; \
      }; \
      trap restore_active EXIT; \
      docker compose --profile fem-gpu build fem-gpu; \
      if ! docker compose --profile fem-gpu run --rm -T \
        --cap-add SYS_ADMIN \
        -e PYTHONPATH=/workspace/packages/fullmag-py/src \
        fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/capture_fem_gpu_nsight.py --preflight-only'; then \
          echo "status=unavailable: Nsight preflight failed in managed fem-gpu fixture image" >&2; \
          exit 2; \
      fi; \
      FULLMAG_ENABLE_NVTX=1 just rebuild-fem-runtime; \
      runtime_root="$(readlink -f "$active")"; \
      test -x "$runtime_root/bin/fullmag-fem-gpu"; \
      test -f "$runtime_root/manifest.json"; \
      if ! docker compose --profile fem-gpu run --rm -T \
        --cap-add SYS_ADMIN \
        -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
        -e PYTHONPATH=/workspace/packages/fullmag-py/src \
        -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
        fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/capture_fem_gpu_nsight.py --preflight-only --runtime-root /workspace/.fullmag/runtime'; then \
          echo "status=unavailable: Nsight preflight failed in rebuilt managed fem-gpu fixture image" >&2; \
          exit 2; \
      fi; \
      docker compose --profile fem-gpu run --rm -T \
        --cap-add SYS_ADMIN \
        -v "$runtime_root:/workspace/.fullmag/runtime:ro" \
        -e PYTHONPATH=/workspace/packages/fullmag-py/src \
        -e FULLMAG_PYTHON=/usr/bin/python3 \
        -e FULLMAG_FEM_RUNTIME_ROOT=/workspace/.fullmag/runtime \
        fem-gpu bash -lc 'cd /workspace && python3 scripts/analysis/capture_fem_gpu_nsight.py --runtime-root /workspace/.fullmag/runtime'

# Build and export one immutable, hash-addressed HYPRE memory-strategy bundle.
# The exporter atomically selects the resulting bundle as fem-gpu-host only
# after its manifest and CUDA architecture contract have validated.
build-fem-hypre-memory-variant variant:
    variant="{{variant}}"; \
      case "$variant" in baseline|umpire|cuda_async|thrust_async) ;; \
        *) echo "unsupported HYPRE memory variant: $variant" >&2; exit 2 ;; \
      esac; \
      FULLMAG_HYPRE_MEMORY_VARIANT="$variant" \
      FULLMAG_FEM_RUNTIME_VARIANT="hypre-${variant//_/-}" \
      ./scripts/export_fem_gpu_runtime.sh

# Build the three variants supported by the pinned HYPRE release. The fourth
# requested candidate is invoked last and must fail closed if HYPRE 3.1.0 does
# not expose --enable-thrust-async; it is never silently mapped to baseline.
build-all-fem-hypre-memory-variants:
    just build-fem-hypre-memory-variant baseline
    just build-fem-hypre-memory-variant umpire
    just build-fem-hypre-memory-variant cuda_async
    just build-fem-hypre-memory-variant thrust_async

# Backward-compatible alias.
rebuild-gpu-runtime:
    just rebuild-fem-runtime

# â”€â”€ Benchmarks â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€

# Run the Box500 FEM CPU/GPU consistency matrix.
# Writes CSV rows and a CPU/GPU summary JSON. Override defaults with
# FULLMAG_BENCH_STEPS, FULLMAG_BENCH_DOMAIN_HMAX, FULLMAG_BENCH_AIRBOX_HMAX,
# FULLMAG_BENCH_INTEGRATORS (or FULLMAG_BENCH_SOLVERS),
# FULLMAG_BENCH_OUTPUT, FULLMAG_BENCH_SUMMARY, FULLMAG_BENCH_REPORT,
# FULLMAG_BENCH_PDF, FULLMAG_BENCH_CASE_TIMEOUT_S,
# FULLMAG_BENCH_STEP_CAP, FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE_T,
# FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL, FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J,
# and FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL. Pass `full` to run until the relax
# torque stop criterion or the step/time guard.
# The recipe intentionally returns non-zero when the
# consistency gate finds a solver mismatch.
bench-fem-box500-consistency mode="quick":
    just ensure-python
    just ensure-managed-fem-runtime
    bench_relax_args=(); \
    bench_integrators="${FULLMAG_BENCH_INTEGRATORS:-${FULLMAG_BENCH_SOLVERS:-heun,rk4,rk23,rk45}}"; \
    bench_case_timeout_s="${FULLMAG_BENCH_CASE_TIMEOUT_S:-300}"; \
    bench_step_cap="${FULLMAG_BENCH_STEP_CAP:-1000}"; \
    if [ "{{mode}}" = "full" ]; then \
      bench_steps="${FULLMAG_BENCH_STEPS:-1000}"; \
      bench_relax_tolerance_t="${FULLMAG_BENCH_RELAX_TORQUE_TOLERANCE_T:-1e-4}"; \
      bench_energy_rtol="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-5e-5}"; \
      bench_energy_atol_j="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-24}"; \
      bench_torque_rtol="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-5e-5}"; \
      bench_relax_args=(--relax-torque-tolerance-t "$bench_relax_tolerance_t"); \
    elif [ "{{mode}}" = "quick" ]; then \
      bench_steps="${FULLMAG_BENCH_STEPS:-10}"; \
      bench_energy_rtol="${FULLMAG_BENCH_CPU_GPU_ENERGY_RTOL:-1e-6}"; \
      bench_energy_atol_j="${FULLMAG_BENCH_CPU_GPU_ENERGY_ATOL_J:-1e-30}"; \
      bench_torque_rtol="${FULLMAG_BENCH_CPU_GPU_TORQUE_RTOL:-1e-6}"; \
    else \
      echo "bench-fem-box500-consistency mode must be quick or full" >&2; \
      exit 2; \
    fi; \
    if [ "$bench_steps" -gt "$bench_step_cap" ]; then \
      bench_steps="$bench_step_cap"; \
    fi; \
    bench_output="${FULLMAG_BENCH_OUTPUT:-/tmp/fullmag_box500_airbox_interaction_matrix.csv}"; \
    bench_summary="${FULLMAG_BENCH_SUMMARY:-/tmp/fullmag_box500_airbox_interaction_matrix_summary.json}"; \
    bench_report="${FULLMAG_BENCH_REPORT:-/tmp/fullmag_box500_airbox_interaction_matrix_report.md}"; \
    bench_pdf="${FULLMAG_BENCH_PDF:-/tmp/fullmag_box500_airbox_interaction_matrix_report.pdf}"; \
    PYTHONPATH=packages/fullmag-py/src \
    FULLMAG_BENCH_DOMAIN_HMAX="${FULLMAG_BENCH_DOMAIN_HMAX:-250e-9}" \
    FULLMAG_BENCH_AIRBOX_HMAX="${FULLMAG_BENCH_AIRBOX_HMAX:-500e-9}" \
    python3 scripts/analysis/fem_gpu_benchmark.py \
      --box500-airbox-interaction-consistency-preset \
      --integrators "$bench_integrators" \
      --steps "$bench_steps" \
      --case-timeout-s "$bench_case_timeout_s" \
      --cpu-gpu-energy-rtol "$bench_energy_rtol" \
      --cpu-gpu-energy-atol "$bench_energy_atol_j" \
      --cpu-gpu-torque-rtol "$bench_torque_rtol" \
      --output "$bench_output" \
      --cpu-gpu-summary-output "$bench_summary" \
      --human-report-output "$bench_report" \
      --pdf-report-output "$bench_pdf" \
      "${bench_relax_args[@]}" \
      --quiet-json-summary

# Run FEM CPU scaling benchmark: tests thread counts 4, 8, 20, 40 across mesh sizes.
# Outputs timing comparison and speedup table.
bench-cpu-scaling:
    just ensure-python
    if [ ! -x '{{gpu_runtime_bin}}' ]; then \
        echo "Managed FEM runtime bundle is missing (used for both FEM CPU and FEM GPU)." >&2; \
        echo "Run: just rebuild-fem-runtime" >&2; \
        exit 2; \
    fi
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" FULLMAG_BIN="{{gpu_runtime_bin}}" ./scripts/bench_fem_cpu_scaling.sh

# Quick version of CPU scaling benchmark (fewer steps, fewer mesh sizes).
bench-cpu-scaling-quick:
    just ensure-python
    if [ ! -x '{{gpu_runtime_bin}}' ]; then \
        echo "Managed FEM runtime bundle is missing (used for both FEM CPU and FEM GPU)." >&2; \
        echo "Run: just rebuild-fem-runtime" >&2; \
        exit 2; \
    fi
    PATH="{{local_bin}}:$PATH" FULLMAG_PYTHON="{{repo_python}}" FULLMAG_BIN="{{gpu_runtime_bin}}" ./scripts/bench_fem_cpu_scaling.sh --quick

# Single-run profiling benchmark. Use with htop/perf to observe CPU utilization.
# Example: just bench-profile auto
bench-profile threads="auto":
    just ensure-python
    if [ ! -x '{{gpu_runtime_bin}}' ]; then \
        echo "Managed FEM runtime bundle is missing (used for both FEM CPU and FEM GPU)." >&2; \
        echo "Run: just rebuild-fem-runtime" >&2; \
        exit 2; \
    fi
    FULLMAG_PYTHON="{{repo_python}}" \
    FULLMAG_FDM_EXECUTION=cpu \
    FULLMAG_FEM_EXECUTION=cpu \
    FULLMAG_CPU_THREADS="{{threads}}" \
    '{{gpu_runtime_bin}}' --headless examples/bench_fem_simple.py

# The validator is deliberately separate from the individual native contracts:
# none of them may be relabelled as the public racetrack qualification.  The
# managed workload launcher writes runtime evidence, while the assembler can
# publish a manifest only after all twelve identity-matched gate artifacts exist.
verify-fdm-gpu-solved-current-racetrack-production:
    bash -euo pipefail -c '\
      evidence_root="${FULLMAG_FDM_GPU_RACETRACK_REPORT_ROOT:-/zfn2/mateuszz/git/fullmag/reports/fdm-gpu-racetrack}"; \
      case "$evidence_root" in /*) ;; *) echo "FULLMAG_FDM_GPU_RACETRACK_REPORT_ROOT must be absolute" >&2; exit 2;; esac; \
      mkdir -p "$evidence_root"; \
      managed_native_root="${FULLMAG_MANAGED_NATIVE_ROOT:-}"; \
      if [ -z "$managed_native_root" ]; then \
        for candidate in /mnt/fullmag-zfn2-native-2 /mnt/fullmag-zfn2-native; do \
          if [ -d "$candidate" ] && [ -w "$candidate" ]; then managed_native_root="$candidate"; break; fi; \
        done; \
      fi; \
      if [ -z "$managed_native_root" ]; then echo "no writable managed native build mount; set FULLMAG_MANAGED_NATIVE_ROOT" >&2; exit 2; fi; \
      source_snapshot="$evidence_root/source-snapshot.v1.json.tmp"; \
      cleanup() { rm -f "$source_snapshot"; }; trap cleanup EXIT INT TERM; \
      python3 scripts/capture_source_snapshot_identity.py --repo-root "{{repo_root}}" --ignore-non-runtime-dirty --qualification-input "tests/standard_problems/transport/racetrack_m1_v1/fixture.v1.json" --output "$source_snapshot"; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-layout-abi-contract; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-charge-native-contract; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-spin-native-contract; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-transport-llg-lifecycle-contract; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-transport-llg-compute-sanitizer; \
      FULLMAG_MANAGED_NATIVE_ROOT="$managed_native_root" just verify-fdm-gpu-m1-spin-sparse-performance-contract; \
      build_dir="$managed_native_root/fdm-gpu-racetrack-qualification"; \
      COMPOSE_PROJECT_NAME="$(bash scripts/resolve_fullmag_compose_project.sh)" docker compose --profile fem-gpu run --rm --no-deps \
        -v "$managed_native_root:$managed_native_root" \
        -v "$evidence_root:$evidence_root" \
        -e FULLMAG_CUDA_ARCHITECTURES="${FULLMAG_CUDA_ARCHITECTURES:-native}" \
        fem-gpu bash -lc "set -euo pipefail; cd /workspace; build_dir=\"$build_dir\"; mkdir -p \"\$build_dir/cargo-home\" \"\$build_dir/cargo-target\"; cmake -S native -B \"\$build_dir/native\" -DCMAKE_CUDA_ARCHITECTURES=\"\$FULLMAG_CUDA_ARCHITECTURES\" -DFULLMAG_ENABLE_CUDA=ON -DFULLMAG_ENABLE_FEM_GPU=OFF -DFULLMAG_USE_MFEM_STACK=OFF -DFULLMAG_FEM_WITH_SLEPC=OFF; cmake --build \"\$build_dir/native\" --target fullmag_fdm; CARGO_HOME=\"\$build_dir/cargo-home\" CARGO_TARGET_DIR=\"\$build_dir/cargo-target\" FULLMAG_FDM_LIB_DIR=\"\$build_dir/native/backends/fdm\" cargo +nightly build -p fullmag-cli --features cuda; workload_status=0; FULLMAG_MANAGED_CONTAINER=1 FULLMAG_FDM_LIB_DIR=\"\$build_dir/native/backends/fdm\" python3 scripts/run_fdm_gpu_racetrack_qualification.py --runtime-bin \"\$build_dir/cargo-target/debug/fullmag\" --build-root \"\$build_dir\" --repo-root /workspace --script /workspace/examples/fdm_gpu_solved_current_skyrmion_racetrack.py --output-root \"$evidence_root/workload\" --session-history-root \"$evidence_root/session-history\" || workload_status=\$?; echo \"racetrack workload exit=\$workload_status; qualification assembler remains fail-closed\""; \
      python3 scripts/collect_fdm_gpu_racetrack_contract_artifacts.py \
        --evidence-root "$evidence_root" \
        --artifact workload-run="$evidence_root/workload/workload-run.v1.json" \
        --artifact runtime-identity="$evidence_root/workload/runtime-identity.v1.json" \
        --artifact runtime-evidence="$evidence_root/workload/evidence/fdm_gpu_solved_current_racetrack_runtime_evidence.v1.json" \
        --log workload-runtime="$evidence_root/workload/runtime.log" \
        --artifact charge-uniform="$managed_native_root/fdm-gpu-m1-charge/fdm-gpu-m1-charge-uniform-v1.json" \
        --artifact charge-layered="$managed_native_root/fdm-gpu-m1-charge/fdm-gpu-m1-charge-layered-v1.json" \
        --artifact charge-snapshot="$managed_native_root/fdm-gpu-m1-charge/fdm-gpu-m1-charge-snapshot-v1.json" \
        --artifact charge-transfer="$managed_native_root/fdm-gpu-m1-charge/fdm-gpu-m1-charge-transfer-audit-v1.json" \
        --artifact spin-diffusion="$managed_native_root/fdm-gpu-m1-spin/fdm-gpu-m1-spin-diffusion-she-v1.json" \
        --artifact spin-public="/zfn2/mateuszz/git/fullmag/reports/fdm-gpu-m1-spin-public/fdm-gpu-m1-spin-public-v1.json" \
        --artifact spin-sparse="/zfn2/mateuszz/git/fullmag/reports/fdm-gpu-m1-spin-sparse-performance/fdm-gpu-m1-spin-sparse-performance-v1.json" || true; \
      python3 scripts/build_fdm_gpu_racetrack_execution_audit.py \
        --evidence-root "$evidence_root" \
        --runtime-evidence "$evidence_root/workload/evidence/fdm_gpu_solved_current_racetrack_runtime_evidence.v1.json" \
        --workload-run "$evidence_root/workload/workload-run.v1.json" \
        --runtime-identity "$evidence_root/workload/runtime-identity.v1.json" \
        --contracts "$evidence_root/fdm_gpu_racetrack_contract_artifacts.v1.json" \
        --output "$evidence_root/execution-audit.v1.json" || true; \
      python3 scripts/produce_fdm_gpu_racetrack_gate_evidence.py \
        --evidence-root "$evidence_root" \
        --source-snapshot "$source_snapshot" \
        --runtime-identity "$evidence_root/workload/runtime-identity.v1.json" \
        --input "{{repo_root}}/examples/fdm_gpu_solved_current_skyrmion_racetrack.py" \
        --fixture "{{repo_root}}/tests/standard_problems/transport/racetrack_m1_v1/fixture.v1.json" \
        --qualification-input "tests/standard_problems/transport/racetrack_m1_v1/fixture.v1.json" || true; \
      python3 scripts/assemble_fdm_gpu_racetrack_qualification.py \
        --evidence-root "$evidence_root" \
        --source-snapshot "$source_snapshot" \
        --runtime-identity "$evidence_root/workload/runtime-identity.v1.json" \
        --input "{{repo_root}}/examples/fdm_gpu_solved_current_skyrmion_racetrack.py" \
        --fixture "{{repo_root}}/tests/standard_problems/transport/racetrack_m1_v1/fixture.v1.json" \
        --qualification-input "tests/standard_problems/transport/racetrack_m1_v1/fixture.v1.json" \
        --execution-audit "$evidence_root/execution-audit.v1.json" || true; \
      python3 scripts/verify_fdm_gpu_racetrack_qualification.py --evidence-root "$evidence_root" --source-snapshot "$source_snapshot"; \
      echo "production-qualified racetrack manifest: $evidence_root/fdm_gpu_solved_current_racetrack_qualification_v1.json"'

# Separate tools provenance; terminal native BC+M2 package, three common runtime-v4 references.
[windows]
verify-boris-fullmag-nf-common-managed-windows job_id commit source_digest native_snapshot_sha256 r0_runtime r1_runtime r2_runtime report_id:
    @PYTHONPATH="{{repo_root}}/packages/fullmag-py/src" {{storage_python}} "{{repo_root}}/scripts/run_boris_fullmag_nf_common_matrix_v3.py" --repo-root {{quote(repo_root)}} --fullmag-managed-job-id {{quote(job_id)}} --fullmag-managed-commit {{quote(commit)}} --fullmag-managed-source-digest {{quote(source_digest)}} --fullmag-managed-native-snapshot-sha256 {{quote(native_snapshot_sha256)}} --boris-runtime-r0 {{quote(r0_runtime)}} --boris-runtime-r1 {{quote(r1_runtime)}} --boris-runtime-r2 {{quote(r2_runtime)}} --managed-report-id {{quote(report_id)}}

# Optional external CPU reference: same admitted backend, task-private dependency prefix.
# Does not run the common-case benchmark or change backend images.
docker-dev-boris-reference attempt config_sha256 source_root reference_asset_image_id maximum_build_seconds:
    @{{storage_python}} "{{repo_root}}/scripts/docker_boris_volume.py" --repo-root "{{repo_root}}" --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --reference-asset-image-id {{quote(reference_asset_image_id)}} --maximum-build-seconds {{quote(maximum_build_seconds)}}

# Scientific qualification only: current same-project package and terminal BORIS prefix.
# No build service, old coordinator, backend restart, or physics qualification claim.
docker-dev-nf-common-qualify attempt config_sha256 source_root producer_attempt producer_receipt_sha256 report_id profile="comparison":
    @{{storage_python}} "{{repo_root}}/scripts/docker_nf_common_volume.py" --repo-root "{{repo_root}}" --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --producer-attempt {{quote(producer_attempt)}} --producer-receipt-sha256 {{quote(producer_receipt_sha256)}} --report-id {{quote(report_id)}} --profile {{quote(profile)}}

# Preview/apply the pinned native preclaim fallback; matching fingerprints always refuse apply.
docker-dev-cancel-preclaim source_root backend_container_id image_id candidate_basename candidate_receipt_sha256 request request_sha256 apply="false":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev_preclaim_cancel.py" --source-root {{quote(source_root)}} --backend-container-id {{quote(backend_container_id)}} --image-id {{quote(image_id)}} --candidate-basename {{quote(candidate_basename)}} --candidate-receipt-sha256 {{quote(candidate_receipt_sha256)}} --request {{quote(request)}} --request-sha256 {{quote(request_sha256)}}{{if apply == "true" { " --apply" } else if apply == "false" { "" } else { error("apply must be true or false") } }}

# Explicit maintenance outside startup, bound to the successful DEV receipt.
docker-dev-maintain-cache attempt config_sha256 source_root:
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" maintain-cache --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}}

# Measure a private copy without publishing a package or changing the running API.
docker-package-trial attempt config_sha256 source_root profile="baseline-v1":
    @{{storage_python}} "{{repo_root}}/scripts/docker_dev.py" --repo-root "{{repo_root}}" measure-package --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --source-root {{quote(source_root)}} --profile {{quote(profile)}}

# Prepare one frozen junction-refinement input through the public CLI; no Submit or Solve.
docker-dev-gsg-mesh-prepare source_root attempt config_sha256 level:
    @{{storage_python}} "{{repo_root}}/scripts/docker_gsg_mesh_preparation.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --level {{quote(level)}}

# Close only the audited GSG input-preflight failure; default invocation is preview-only.
docker-dev-gsg-prestart-close source_root attempt config_sha256 preview_sha256="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_gsg_mesh_preparation.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --level 'retained-corner12p5' --close-prestart {{if preview_sha256 == "" { "" } else { "--preview-sha256 " + quote(preview_sha256) } }}

# One approved postprocessing series over retained GSG current/field results; no Solve.
docker-dev-gsg-reference source_root attempt config_sha256 mode request_sha256="" work_profile="":
    @{{storage_python}} "{{repo_root}}/scripts/docker_gsg_reference.py" --source-root {{quote(source_root)}} --attempt {{quote(attempt)}} --config-sha256 {{quote(config_sha256)}} --mode {{quote(mode)}} {{if request_sha256 == "" { "" } else { "--request-sha256 " + quote(request_sha256) } }} {{if work_profile == "" { "" } else { "--work-profile " + quote(work_profile) } }}
