#!/usr/bin/env bash
# Run every just recipe through the project storage boundary.
#
# `just` starts one shell per recipe line by default.  A dependency-only
# preflight therefore cannot export CARGO_TARGET_DIR, TMPDIR, or the managed
# compatibility paths to the command that follows it.  This adapter is the
# shell boundary instead: resolve and prepare first, then run the complete
# recipe body in the same process environment.
set -euo pipefail

if [ "$#" -lt 1 ]; then
  echo "[fullmag just] expected the recipe body as the only shell argument" >&2
  exit 2
fi

podman_desktop_positional=0
if [ "$#" -ge 2 ]; then
  podman_desktop_body='^\./scripts/(build_desktop_linux_podman|test_desktop_linux_podman|build_installer_linux_podman|run_desktop_linux_podman)\.sh --source-root "[^"]+"( --gui-diag)? "\$@"$'
  if [[ "$1" =~ ${podman_desktop_body} ]]; then
    podman_desktop_positional=1
  else
    echo "[fullmag just] expected the recipe body as the only shell argument" >&2
    exit 2
  fi
fi

is_windows_shell() {
  case "${OS:-}" in
    Windows_NT) return 0 ;;
  esac
  case "$(uname -s 2>/dev/null || true)" in
    MINGW*|MSYS*|CYGWIN*) return 0 ;;
  esac
  return 1
}

recipe="$1"
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/.." && pwd)"
resolver="${repo_root}/scripts/fullmag_storage.py"
python_cmd="${FULLMAG_STORAGE_PYTHON:-}"
if [ -n "${python_cmd}" ] && is_windows_shell && command -v cygpath >/dev/null 2>&1 && [[ "${python_cmd}" == *\\* || "${python_cmd}" =~ ^[A-Za-z]:[\\/] ]]; then
  python_cmd="$(cygpath -u "${python_cmd}")"
fi
if [ -n "${python_cmd}" ] && ! "${python_cmd}" -c 'import sys; assert sys.version_info.major == 3' >/dev/null 2>&1; then
  python_cmd=""
fi
if [ -z "${python_cmd}" ]; then
  python_candidates=(python3 python)
  if is_windows_shell; then
    python_candidates=()
    # A WindowsApps alias can precede a working interpreter in PATH.
    while IFS= read -r candidate; do
      [ -n "${candidate}" ] && python_candidates+=("${candidate}")
    done < <(type -aP python python3 2>/dev/null || true)
  fi
  for python_candidate in "${python_candidates[@]}"; do
    candidate_path=""
    if command -v "${python_candidate}" >/dev/null 2>&1; then
      candidate_path="$(command -v "${python_candidate}")"
    elif [ -f "${python_candidate}" ]; then
      candidate_path="${python_candidate}"
    fi
    if [ -n "${candidate_path}" ] && "${candidate_path}" -c 'import sys; assert sys.version_info.major == 3' >/dev/null 2>&1; then
      python_cmd="${candidate_path}"
      break
    fi
  done
fi
if [ -z "${python_cmd}" ]; then
  echo "[fullmag just] Python is required for the storage resolver" >&2
  exit 2
fi

# Recipe bodies also invoke Python by name. Keep them on the interpreter
# that passed the probe, without changing the host's persistent PATH.
export PATH="$(dirname "${python_cmd}"):${PATH}"
# Nested launchers may run under a fresh Windows Bash process where the
# POSIX-form PATH entry is not preserved. Pass the tested absolute interpreter
# explicitly so they cannot fall back to the WindowsApps alias.
export FULLMAG_STORAGE_PYTHON="${python_cmd}"

if [ ! -f "${resolver}" ]; then
  echo "[fullmag just] common storage resolver is missing: ${resolver}" >&2
  exit 2
fi

# Python on Windows cannot resolve the POSIX `/usr/bin/bash` entry that Git
# Bash exposes in PATH. Pass an absolute Windows executable to the managed
# runner so nested recipe shells inherit the resolved storage environment.
bash_executable="bash"
if is_windows_shell && command -v cygpath >/dev/null 2>&1; then
  bash_path="$(command -v bash)"
  if [[ "${bash_path}" == /* ]]; then
    bash_executable="$(cygpath -w "${bash_path}")"
  fi
fi

# Podman Linux desktop recipes mount the checkout read-only and keep Cargo/pnpm
# caches in dedicated Podman named volumes. Skip prepare-links --compat so
# `<repo>/target` and `<repo>/.fullmag` symlinks are never created in the tree.
if [ "${podman_desktop_positional}" -eq 1 ]; then
  podman_desktop_pattern='^\./scripts/(build_desktop_linux_podman|test_desktop_linux_podman|build_installer_linux_podman|run_desktop_linux_podman)\.sh --source-root "([^"]+)"( --gui-diag)? "\$@"$'
  if [[ ! "${recipe}" =~ ${podman_desktop_pattern} ]]; then
    echo "[fullmag just] invalid Podman desktop recipe" >&2
    exit 2
  fi
  podman_script="${script_dir}/${BASH_REMATCH[1]}.sh"
  podman_gui_flag="${BASH_REMATCH[3]:-}"
  "${python_cmd}" -B "${resolver}" resolve --repo-root "${repo_root}" --profile desktop-podman >/dev/null
  podman_exec_args=("${bash_executable}" "${podman_script}" --source-root "${repo_root}")
  if [ -n "${podman_gui_flag}" ]; then
    podman_exec_args+=(--gui-diag)
  fi
  if [ "$#" -gt 2 ]; then
    podman_exec_args+=("${@:3}")
  fi
  exec "${podman_exec_args[@]}"
fi

# A remote dispatch needs no local build lock or compatibility links.
# GitHub records the source commit, run status and artifacts.
case "${recipe}" in
  *"scripts/ci/dispatch_desktop_release.py"*)
    release_recipe="^python3? -B scripts/ci/dispatch_desktop_release[.]py '(both|linux|windows)'$"
    if [[ ! "${recipe}" =~ ${release_recipe} ]]; then
      echo "[fullmag just] invalid desktop release request" >&2
      exit 2
    fi
    platform="${BASH_REMATCH[1]}"
    "${python_cmd}" -B "${resolver}" resolve --repo-root "${repo_root}" --profile desktop-release >/dev/null
    exec "${python_cmd}" -B "${script_dir}/ci/dispatch_desktop_release.py" "${platform}"
    ;;
esac

# Inventory must not create build links, scratch storage or a new engine volume.
inventory_pattern="^python3? \"[^\"]+/scripts/docker_storage_inventory.py\" --mode '(fast|deep)' --scope '(packages|all|control|cargo|pnpm|layers|builder)'$"
metrics_pattern="^python3? \"[^\"]+/scripts/docker_storage_inventory.py\" --measure-project '(fullmag-master|fullmag-worktree-[a-z0-9_-]+)'$"
if [[ "${recipe}" =~ ${inventory_pattern} ]]; then
  exec "${python_cmd}" -B "${script_dir}/docker_storage_inventory.py" --mode "${BASH_REMATCH[1]}" --scope "${BASH_REMATCH[2]}"
elif [[ "${recipe}" =~ ${metrics_pattern} ]]; then
  exec "${python_cmd}" -B "${script_dir}/docker_storage_inventory.py" --measure-project "${BASH_REMATCH[1]}"
elif [[ "${recipe}" == *"scripts/docker_storage_inventory.py"* ]]; then
  echo "[fullmag just] invalid storage inventory options" >&2
  exit 2
fi

# Worktree administration owns its storage lock and lifecycle receipt. The
# generic build runner would create a target link before cleanup and rewrite
# build-status.json after the build directory had already been retired.
worktree_recipe='^python3? "[^"]+/scripts/(fullmag_storage[.]py|worktree_lifecycle[.]py)" (register|finish|close|gc|trim-cache) '
if [[ "${recipe}" =~ ${worktree_recipe} ]]; then
  exec "${python_cmd}" -B "${script_dir}/just_worktree.py" "${recipe}"
fi

# Closed continuation for one explicitly verified ledger migration.
case "${recipe}" in
  *"scripts/docker_group_ledger_finish_host.py"*)
    ledger_finish_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_group_ledger_finish_host.py\" --repo-root \"[^\"]+\" --source-root '([^']+)' --promotion-attempt '([0-9a-f]{32})' --promotion-sha256 '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --completed-finish '([0-9a-f]{32}|)' --completed-finish-sha256 '([0-9a-f]{64}|)' --failed-development '([0-9a-f]{32}|)' --failed-development-sha256 '([0-9a-f]{64}|)'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${ledger_finish_pattern} ]]; then
      echo "[fullmag just] invalid group ledger finish recipe" >&2
      exit 2
    fi
    ledger_finish_args=(--repo-root "${repo_root}" --source-root "${BASH_REMATCH[1]}"
      --promotion-attempt "${BASH_REMATCH[2]}" --promotion-sha256 "${BASH_REMATCH[3]}"
      --image-id "${BASH_REMATCH[4]}" --completed-finish "${BASH_REMATCH[5]}"
      --completed-finish-sha256 "${BASH_REMATCH[6]}" --failed-development "${BASH_REMATCH[7]}"
      --failed-development-sha256 "${BASH_REMATCH[8]}")
    if [[ -n "${BASH_REMATCH[9]:-}" ]]; then ledger_finish_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_group_ledger_finish_host.py" "${ledger_finish_args[@]}"
    ;;
esac

# Ledger migration bootstrap owns its Docker storage boundary and fixed argv.
case "${recipe}" in
  *"scripts/docker_group_ledger_bootstrap_host.py"*)
    ledger_bootstrap_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_group_ledger_bootstrap_host.py\" --repo-root \"[^\"]+\" --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})' --port '([0-9]{1,5})'( --apply)?( --allow-prepared-session)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${ledger_bootstrap_pattern} ]]; then
      echo "[fullmag just] invalid group ledger bootstrap recipe" >&2
      exit 2
    fi
    ledger_bootstrap_args=(--repo-root "${repo_root}" --attempt "${BASH_REMATCH[1]}"
      --config-sha256 "${BASH_REMATCH[2]}" --source-root "${BASH_REMATCH[3]}"
      --image-id "${BASH_REMATCH[4]}" --port "${BASH_REMATCH[5]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then ledger_bootstrap_args+=(--apply); fi
    if [[ -n "${BASH_REMATCH[7]:-}" ]]; then ledger_bootstrap_args+=(--allow-prepared-session); fi
    exec "${python_cmd}" -B "${script_dir}/docker_group_ledger_bootstrap_host.py" "${ledger_bootstrap_args[@]}"
    ;;
esac

# Migration inspection/transfer and promotion use exact argv under group leases.
case "${recipe}" in
  *"scripts/docker_group_ledger_relocation_host.py"*)
    ledger_relocation_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_group_ledger_relocation_host.py\" --repo-root \"[^\"]+\" --source-root '([^']+)' --bootstrap-attempt '([0-9a-f]{32})' --bootstrap-sha256 '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --mode '(inspect|transfer)'( --request '(group-ledger-relocation-inspect/attempts/[0-9a-f]{32}/request\\.json)' --request-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${ledger_relocation_pattern} ]]; then
      echo "[fullmag just] invalid group ledger relocation recipe" >&2
      exit 2
    fi
    ledger_relocation_args=(--repo-root "${repo_root}" --source-root "${BASH_REMATCH[1]}"
      --bootstrap-attempt "${BASH_REMATCH[2]}" --bootstrap-sha256 "${BASH_REMATCH[3]}"
      --image-id "${BASH_REMATCH[4]}" --mode "${BASH_REMATCH[5]}")
    if [[ "${BASH_REMATCH[5]}" == "transfer" && -n "${BASH_REMATCH[6]:-}" ]]; then
      ledger_relocation_args+=(--request "${BASH_REMATCH[7]}" --request-sha256 "${BASH_REMATCH[8]}")
    elif [[ "${BASH_REMATCH[5]}" != "inspect" || -n "${BASH_REMATCH[6]:-}" ]]; then
      echo "[fullmag just] ledger transfer needs the exact inspection request pair" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_group_ledger_relocation_host.py" "${ledger_relocation_args[@]}"
    ;;
  *"scripts/docker_group_ledger_promote_host.py"*)
    ledger_promote_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_group_ledger_promote_host.py\" --repo-root \"[^\"]+\" --source-root '([^']+)' --bootstrap-attempt '([0-9a-f]{32})' --bootstrap-sha256 '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --relocation-receipt '(group-ledger-relocation/attempts/[0-9a-f]{32}/relocation\\.json)' --relocation-receipt-sha256 '([0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${ledger_promote_pattern} ]]; then
      echo "[fullmag just] invalid group ledger promotion recipe" >&2
      exit 2
    fi
    ledger_promote_args=(--repo-root "${repo_root}" --source-root "${BASH_REMATCH[1]}"
      --bootstrap-attempt "${BASH_REMATCH[2]}" --bootstrap-sha256 "${BASH_REMATCH[3]}"
      --image-id "${BASH_REMATCH[4]}" --relocation-receipt "${BASH_REMATCH[5]}"
      --relocation-receipt-sha256 "${BASH_REMATCH[6]}")
    if [[ -n "${BASH_REMATCH[7]:-}" ]]; then ledger_promote_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_group_ledger_promote_host.py" "${ledger_promote_args[@]}"
    ;;
esac

# The prepared accepted request uses its validated running group's volume boundary.
case "${recipe}" in
  *"scripts/docker_dev_submit_accepted.py"*)
    accepted_submit_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_submit_accepted.py\" --repo-root \"[^\"]+\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-snapshot-sha256 '([0-9a-f]{64})' --request-relative '(verification/[A-Za-z0-9._/-]+)' --request-sha256 '([0-9a-f]{64})'( --operation 'materialize' --payload-fingerprint '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${accepted_submit_pattern} ]]; then
      echo "[fullmag just] invalid accepted submission recipe" >&2
      exit 2
    fi
    accepted_submit_args=(--repo-root "${repo_root}" --source-root "${BASH_REMATCH[1]}"
      --attempt "${BASH_REMATCH[2]}" --config-sha256 "${BASH_REMATCH[3]}"
      --source-snapshot-sha256 "${BASH_REMATCH[4]}" --request-relative "${BASH_REMATCH[5]}"
      --request-sha256 "${BASH_REMATCH[6]}")
    if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
      accepted_submit_args+=(--operation materialize --payload-fingerprint "${BASH_REMATCH[8]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_submit_accepted.py" "${accepted_submit_args[@]}"

    ;;
esac

# Closed scientific route, before diagnostic/storage shortcuts; never eval argv.
case "${recipe}" in
  *"scripts/docker_volume_no_spawn_cancellation.py"*)
    no_spawn_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_no_spawn_cancellation.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --process-receipt-sha256 '([0-9a-f]{64})' (--request|--control-request-relative-path) '([^']+)' --request-sha256 '([0-9a-f]{64})'( --apply)?( --reconcile-loader-failure '([0-9a-f]{32})' --failed-receipt-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${no_spawn_pattern} ]]; then
      echo "[fullmag just] invalid native no-spawn cancellation recipe" >&2
      exit 2
    fi
    no_spawn_args=(--source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}"
      --image-id "${BASH_REMATCH[3]}" --process-receipt-sha256 "${BASH_REMATCH[4]}"
      "${BASH_REMATCH[5]}" "${BASH_REMATCH[6]}" --request-sha256 "${BASH_REMATCH[7]}")
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then no_spawn_args+=(--apply); fi
    if [[ -n "${BASH_REMATCH[9]:-}" ]]; then no_spawn_args+=(--reconcile-loader-failure "${BASH_REMATCH[10]}" --failed-receipt-sha256 "${BASH_REMATCH[11]}"); fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_no_spawn_cancellation.py" "${no_spawn_args[@]}"
    ;;
  *"scripts/docker_volume_startup_diagnostic.py"*)
    startup_inspection_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_startup_diagnostic.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --report '(verification/[A-Za-z0-9._/-]+\\.json)'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${startup_inspection_pattern} ]]; then
      echo "[fullmag just] invalid read-only startup diagnostic inspection recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_startup_diagnostic.py" \
      --source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}" \
      --image-id "${BASH_REMATCH[3]}" --report "${BASH_REMATCH[4]}"
    ;;
  *"scripts/docker_volume_stop_startup_diagnostic.py"*)
    startup_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_stop_startup_diagnostic.py\" --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})' --request '(verification/[A-Za-z0-9._/-]+\\.json)' --request-sha256 '([0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${startup_stop_pattern} ]]; then
      echo "[fullmag just] invalid startup diagnostic stop recipe" >&2
      exit 2
    fi
    startup_stop_args=(--source-root "${BASH_REMATCH[1]}" --image-id "${BASH_REMATCH[2]}"
      --request "${BASH_REMATCH[3]}" --request-sha256 "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then startup_stop_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_stop_startup_diagnostic.py" "${startup_stop_args[@]}"
    ;;
  *"scripts/docker_dev_preclaim_cancel.py"*)
    preclaim_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_preclaim_cancel.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --candidate-basename '(published|\\.backend-package-candidate-[A-Za-z0-9._-]+)' --candidate-receipt-sha256 '([0-9a-f]{64})' --request '(verification/[A-Za-z0-9._/-]+)' --request-sha256 '([0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${preclaim_pattern} ]]; then
      echo "[fullmag just] invalid native preclaim cancellation recipe" >&2
      exit 2
    fi
    preclaim_args=(--source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}"
      --image-id "${BASH_REMATCH[3]}" --candidate-basename "${BASH_REMATCH[4]}"
      --candidate-receipt-sha256 "${BASH_REMATCH[5]}" --request "${BASH_REMATCH[6]}"
      --request-sha256 "${BASH_REMATCH[7]}")
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then preclaim_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_preclaim_cancel.py" "${preclaim_args[@]}"
    ;;
  *"scripts/docker_nf_common_volume.py"*)
    nf_volume_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_nf_common_volume.py\" --repo-root \"[^\"]+\" --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --producer-attempt '([0-9a-f]{32})' --producer-receipt-sha256 '([0-9a-f]{64})' --report-id '([0-9a-f]{32})'( --profile '(comparison|fixed-m-iterations-1248)')?$"
    if [[ ! "${recipe}" =~ ${nf_volume_pattern} ]]; then
      echo "[fullmag just] invalid fixed volume N/F qualification recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_nf_common_volume.py" --repo-root "${repo_root}" \
      --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}" --source-root "${BASH_REMATCH[3]}" \
      --producer-attempt "${BASH_REMATCH[4]}" --producer-receipt-sha256 "${BASH_REMATCH[5]}" --report-id "${BASH_REMATCH[6]}" --profile "${BASH_REMATCH[8]:-comparison}"
    ;;
esac

# Fixed BORIS prefix producer route precedes every diagnostic/storage shortcut.
case "${recipe}" in
  *"scripts/docker_boris_volume.py"*)
    boris_volume_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_boris_volume.py\" --repo-root \"[^\"]+\" --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --reference-asset-image-id '(sha256:[0-9a-f]{64})' --maximum-build-seconds '([0-9]{1,5})'$"
    if [[ ! "${recipe}" =~ ${boris_volume_pattern} ]]; then
      echo "[fullmag just] invalid fixed volume BORIS producer recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_boris_volume.py" --repo-root "${repo_root}" \
      --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}" \
      --source-root "${BASH_REMATCH[3]}" --reference-asset-image-id "${BASH_REMATCH[4]}" \
      --maximum-build-seconds "${BASH_REMATCH[5]}"
    ;;
esac

# The common-case route has exact argv before all diagnostic substring shortcuts.
case "${recipe}" in
  *"scripts/run_boris_fullmag_nf_common_matrix_v3.py"*)
    nf_matrix_pattern="^PYTHONPATH=\"[^\"]+/packages/fullmag-py/src\" [^[:space:]]+ \"[^\"]+/scripts/run_boris_fullmag_nf_common_matrix_v3.py\" --repo-root '([^']|'\\\\'')+' --fullmag-managed-job-id '([0-9a-f]{32})' --fullmag-managed-commit '([0-9a-f]{40})' --fullmag-managed-source-digest '([0-9a-f]{64})' --fullmag-managed-native-snapshot-sha256 '([0-9a-f]{64})' --boris-runtime-r0 '([0-9a-f]{32})' --boris-runtime-r1 '([0-9a-f]{32})' --boris-runtime-r2 '([0-9a-f]{32})' --managed-report-id '([0-9a-f]{32})'$"
    if [[ "${recipe}" =~ ${nf_matrix_pattern} ]]; then
      export PYTHONPATH="${repo_root}/packages/fullmag-py/src"
      exec "${python_cmd}" "${script_dir}/run_boris_fullmag_nf_common_matrix_v3.py" --repo-root "${repo_root}" --fullmag-managed-job-id "${BASH_REMATCH[2]}" --fullmag-managed-commit "${BASH_REMATCH[3]}" --fullmag-managed-source-digest "${BASH_REMATCH[4]}" --fullmag-managed-native-snapshot-sha256 "${BASH_REMATCH[5]}" --boris-runtime-r0 "${BASH_REMATCH[6]}" --boris-runtime-r1 "${BASH_REMATCH[7]}" --boris-runtime-r2 "${BASH_REMATCH[8]}" --managed-report-id "${BASH_REMATCH[9]}"
    fi
    echo "[fullmag just] invalid fixed managed Fullmag N/F matrix recipe" >&2
    exit 2
    ;;
esac

# Frozen coordinator provisioning must be admitted before diagnostic markers.
case "${recipe}" in
  *"scripts/launch_accepted_closed_loop_runtime.py"*)
    closed_loop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/launch_accepted_closed_loop_runtime.py\" --request '([^']+)' --request-sha256 '([0-9a-f]{64})'$"
    if [[ ! "${recipe}" =~ ${closed_loop_pattern} ]]; then
      echo "[fullmag just] invalid closed-loop runtime recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/launch_accepted_closed_loop_runtime.py" --request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
    ;;
  *"scripts/local_runner/coordinator_image.py"*)
    coordinator_base_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/coordinator_image.py\" provision-base --repo-root '([^']+)'$"
    if [[ "${recipe}" =~ ${coordinator_base_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/coordinator_image.py" provision-base --repo-root "${repo_root}"
    fi
    coordinator_context_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/coordinator_image.py\" prepare-image-context --repo-root '([^']+)' --source commit --ref '([a-f0-9]{40})'$"
    if [[ "${recipe}" =~ ${coordinator_context_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/coordinator_image.py" prepare-image-context --repo-root "${repo_root}" --source commit --ref "${BASH_REMATCH[2]}"
    fi
    coordinator_image_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/coordinator_image.py\" build-image --repo-root '([^']+)' --context '([^']+)' --context-sha256 '([a-f0-9]{64})' --tag '(fullmag/build-runner:[a-z0-9][a-z0-9_.-]{0,100})'$"
    if [[ "${recipe}" =~ ${coordinator_image_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/coordinator_image.py" build-image --repo-root "${repo_root}" --context "${BASH_REMATCH[2]}" --context-sha256 "${BASH_REMATCH[3]}" --tag "${BASH_REMATCH[4]}"
    fi
    echo "[fullmag just] invalid frozen coordinator image recipe" >&2
    exit 2
    ;;
esac

# Admit this fixed helper before generic diagnostic substring handling, so a
# composite command cannot use a diagnostic marker to bypass its argument check.
case "${recipe}" in
  *"scripts/bootstrap_docker_toolchain.py"*)
    toolchain_bootstrap_pattern='^[^[:space:]]+ "[^"]+/scripts/bootstrap_docker_toolchain.py" --repo-root "[^"]+"( --direct-development( --prepare-development-images)?)?$'
    if [[ ! "${recipe}" =~ ${toolchain_bootstrap_pattern} ]]; then
      echo "[fullmag just] invalid Docker toolchain bootstrap recipe" >&2
      exit 2
    fi
    # This fresh-host operation owns its own storage initialization, global
    # heavy lock, and enrolled-runner admission. Do not run prepare-links or
    # the generic runner around it.
    toolchain_mode=()
    if [[ "${recipe}" == *" --direct-development"* ]]; then toolchain_mode+=(--direct-development); fi
    if [[ "${recipe}" == *" --prepare-development-images" ]]; then toolchain_mode+=(--prepare-development-images); fi
    exec "${python_cmd}" "${script_dir}/bootstrap_docker_toolchain.py" --repo-root "${repo_root}" "${toolchain_mode[@]}"
    ;;
  *"scripts/recover_docker_orphan.py"*)
    orphan_recovery_pattern="^[^[:space:]]+ \"[^\"]+/scripts/recover_docker_orphan.py\" --pins '([^']+)' --target-container '([0-9a-f]{64})' --project '(fullmag-(master|worktree-[a-z0-9._-]+))' --diagnostics-root '([^']+)'( --resume-before-stop)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${orphan_recovery_pattern} ]]; then
      echo "[fullmag just] invalid controlled worker orphan recovery recipe" >&2
      exit 2
    fi
    # Execute fixed argv, not the supplied shell text. Keep the normal storage
    # preflight and terminal execution receipt around this operator operation.
    orphan_pins="${BASH_REMATCH[1]}"
    orphan_container="${BASH_REMATCH[2]}"
    orphan_project="${BASH_REMATCH[3]}"
    orphan_diagnostics="${BASH_REMATCH[5]}"
    orphan_resume=()
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      orphan_resume=(--resume-before-stop)
    fi
    exec "${python_cmd}" "${resolver}" run --repo-root "${repo_root}" --profile docker-all-gpu -- \
      "${python_cmd}" "${script_dir}/recover_docker_orphan.py" --pins "${orphan_pins}" \
      --target-container "${orphan_container}" --project "${orphan_project}" \
      --diagnostics-root "${orphan_diagnostics}" "${orphan_resume[@]}"
    ;;
  *"scripts/docker_volume_stop_failed.py"*)
    prepared_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_stop_failed.py\" --failure-variant prepared-unclaimed-v1 --source-root '([^']+)' --container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --process-receipt-sha256 '([0-9a-f]{64})' --activation-attempt '([0-9a-f]{32})' --prepared-target '([^']+)' --prepared-target-sha256 '([0-9a-f]{64})'( --apply --expected-plan-sha256 '([0-9a-f]{64})'( --continue-intent-sha256 '([0-9a-f]{64})')?)?[[:space:]]*$"
    if [[ "${recipe}" =~ ${prepared_stop_pattern} ]]; then
      prepared_stop_args=(--failure-variant prepared-unclaimed-v1 --source-root "${BASH_REMATCH[1]}"
        --container-id "${BASH_REMATCH[2]}" --image-id "${BASH_REMATCH[3]}"
        --process-receipt-sha256 "${BASH_REMATCH[4]}" --activation-attempt "${BASH_REMATCH[5]}"
        --prepared-target "${BASH_REMATCH[6]}" --prepared-target-sha256 "${BASH_REMATCH[7]}")
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
        prepared_stop_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[9]}")
      fi
      if [[ -n "${BASH_REMATCH[10]:-}" ]]; then
        prepared_stop_args+=(--continue-intent-sha256 "${BASH_REMATCH[11]}")
      fi
      exec "${python_cmd}" -B "${script_dir}/docker_volume_stop_failed.py" "${prepared_stop_args[@]}"
      exit 0
    fi
    volume_stop_failed_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_stop_failed.py\" --source-root '[^']+' --container-id '[0-9a-f]{64}' --image-id 'sha256:[0-9a-f]{64}' --process-receipt-sha256 '[0-9a-f]{64}'( --terminal-only)?( --preservation-profile retained-scientific-preservation[.]v2)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${volume_stop_failed_pattern} ]]; then
      echo "[fullmag just] invalid failed DEV supervisor stop recipe" >&2
      exit 2
    fi
    exec "${bash_executable}" -euo pipefail -c "${recipe}"
    ;;
  *"scripts/docker_dev_failed_build_recovery.py"*)
    failed_build_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_failed_build_recovery.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --attempt '([0-9a-f]{32})'( --request '(verification/failed-build-recovery/[0-9a-f]{32}/[0-9a-f]{32}/request.json)' --request-sha256 '([0-9a-f]{64})')?( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${failed_build_pattern} ]]; then
      echo "[fullmag just] invalid failed repair-build recovery recipe" >&2
      exit 2
    fi
    failed_build_args=(--source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}"
      --image-id "${BASH_REMATCH[3]}" --attempt "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
      failed_build_args+=(--request "${BASH_REMATCH[6]}" --request-sha256 "${BASH_REMATCH[7]}")
    fi
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
      if [[ -z "${BASH_REMATCH[5]:-}" ]]; then
        echo "[fullmag just] failed build apply requires reviewed request pins" >&2
        exit 2
      fi
      failed_build_args+=(--apply)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_failed_build_recovery.py" "${failed_build_args[@]}"
    ;;
  *"scripts/docker_volume_succeeded_guest_abandon.py"*)
    abandoned_guest_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_succeeded_guest_abandon.py\" --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})' --request '(verification/[A-Za-z0-9._/-]+\\.json)' --request-sha256 '([0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${abandoned_guest_pattern} ]]; then
      echo "[fullmag just] invalid diagnostic guest abandonment recipe" >&2
      exit 2
    fi
    abandoned_guest_args=(--source-root "${BASH_REMATCH[1]}" --image-id "${BASH_REMATCH[2]}"
      --request "${BASH_REMATCH[3]}" --request-sha256 "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then abandoned_guest_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_succeeded_guest_abandon.py" "${abandoned_guest_args[@]}"
    ;;
  *"scripts/docker_gsg_mesh_preparation.py"*)
    gsg_close_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_gsg_mesh_preparation.py\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --level 'retained-corner12p5' --close-prestart( --preview-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ "${recipe}" =~ ${gsg_close_pattern} ]]; then
      gsg_close_args=(--source-root "${BASH_REMATCH[1]}" --attempt "${BASH_REMATCH[2]}"
        --config-sha256 "${BASH_REMATCH[3]}" --level retained-corner12p5 --close-prestart)
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then gsg_close_args+=(--preview-sha256 "${BASH_REMATCH[5]}"); fi
      exec "${python_cmd}" -B "${script_dir}/docker_gsg_mesh_preparation.py" "${gsg_close_args[@]}"
    fi
    gsg_mesh_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_gsg_mesh_preparation.py\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --level '(50|35|25|corner25|corner12p5|retained-corner25|retained-edges92|retained-corner12p5)'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${gsg_mesh_pattern} ]]; then
      echo "[fullmag just] invalid GSG mesh preparation recipe" >&2
      exit 2
    fi
    gsg_mesh_args=(--source-root "${BASH_REMATCH[1]}" --attempt "${BASH_REMATCH[2]}"
      --config-sha256 "${BASH_REMATCH[3]}" --level "${BASH_REMATCH[4]}")
    exec "${python_cmd}" -B "${script_dir}/docker_gsg_mesh_preparation.py" "${gsg_mesh_args[@]}"
    ;;
  *"scripts/docker_gsg_reference.py"*)
    gsg_reference_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_gsg_reference.py\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --mode '(prepare|preflight|run|junction-fine-preflight|junction-fine-run)'( --request-sha256 '([0-9a-f]{64})')?( --work-profile '(gsg_junction_fine_reference_v1|gsg_junction_fine_reference_86k_v1)')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${gsg_reference_pattern} ]]; then
      echo "[fullmag just] invalid GSG reference recipe" >&2
      exit 2
    fi
    gsg_reference_args=(--source-root "${BASH_REMATCH[1]}" --attempt "${BASH_REMATCH[2]}"
      --config-sha256 "${BASH_REMATCH[3]}" --mode "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then gsg_reference_args+=(--request-sha256 "${BASH_REMATCH[6]}"); fi
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then gsg_reference_args+=(--work-profile "${BASH_REMATCH[8]}"); fi
    exec "${python_cmd}" -B "${script_dir}/docker_gsg_reference.py" "${gsg_reference_args[@]}"
    ;;
  *"scripts/docker_readonly_result_archive.py"*)
    archive_prepare_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_readonly_result_archive.py\" --source-root '([^']+)' --review '([^']+)' --review-sha256 '([0-9a-f]{64})'( --preview)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${archive_prepare_pattern} ]]; then
      echo "[fullmag just] invalid readonly archive preparation recipe" >&2
      exit 2
    fi
    archive_prepare_args=(--source-root "${BASH_REMATCH[1]}" --review "${BASH_REMATCH[2]}" --review-sha256 "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then archive_prepare_args+=(--preview); fi
    exec "${python_cmd}" -B "${script_dir}/docker_readonly_result_archive.py" "${archive_prepare_args[@]}"
    ;;
  *"scripts/docker_volume_succeeded_namespace_recovery.py"*)
    succeeded_namespace_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_succeeded_namespace_recovery.py\" --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})' --request '(verification/[A-Za-z0-9_./-]+\\.json)' --request-sha256 '([0-9a-f]{64})'( --apply| --snapshot| --layer-snapshot| --retire| --recreate| --native| --resume| --finish-stop| --finish-stop --apply| --finish-retirement| --finish-retirement --apply| --finish-failed-recreate| --finish-failed-recreate --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${succeeded_namespace_pattern} ]]; then
      echo "[fullmag just] invalid succeeded namespace stop recipe" >&2
      exit 2
    fi
    succeeded_namespace_args=(--source-root "${BASH_REMATCH[1]}" --image-id "${BASH_REMATCH[2]}"
      --request "${BASH_REMATCH[3]}" --request-sha256 "${BASH_REMATCH[4]}")
    if [[ "${BASH_REMATCH[5]:-}" == " --apply" ]]; then succeeded_namespace_args+=(--apply);
    elif [[ "${BASH_REMATCH[5]:-}" == " --snapshot" ]]; then succeeded_namespace_args+=(--snapshot);
    elif [[ "${BASH_REMATCH[5]:-}" == " --layer-snapshot" ]]; then succeeded_namespace_args+=(--layer-snapshot);
    elif [[ "${BASH_REMATCH[5]:-}" == " --retire" ]]; then succeeded_namespace_args+=(--retire);
    elif [[ "${BASH_REMATCH[5]:-}" == " --recreate" ]]; then succeeded_namespace_args+=(--recreate);
    elif [[ "${BASH_REMATCH[5]:-}" == " --native" ]]; then succeeded_namespace_args+=(--native);
    elif [[ "${BASH_REMATCH[5]:-}" == " --resume" ]]; then succeeded_namespace_args+=(--resume);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-stop" ]]; then succeeded_namespace_args+=(--finish-stop);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-stop --apply" ]]; then succeeded_namespace_args+=(--finish-stop --apply);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-retirement" ]]; then succeeded_namespace_args+=(--finish-retirement);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-retirement --apply" ]]; then succeeded_namespace_args+=(--finish-retirement --apply);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-failed-recreate" ]]; then succeeded_namespace_args+=(--finish-failed-recreate);
    elif [[ "${BASH_REMATCH[5]:-}" == " --finish-failed-recreate --apply" ]]; then succeeded_namespace_args+=(--finish-failed-recreate --apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_succeeded_namespace_recovery.py" "${succeeded_namespace_args[@]}"
    ;;
  *"scripts/docker_candidate_history.py"*)
    candidate_history_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_candidate_history.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --build-attempt '([0-9a-f]{32})' --candidate-receipt-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${candidate_history_pattern} ]]; then
      echo "[fullmag just] invalid candidate history diagnostic recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_candidate_history.py" --source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}" --image-id "${BASH_REMATCH[3]}" --build-attempt "${BASH_REMATCH[4]}" --candidate-receipt-sha256 "${BASH_REMATCH[5]}"
    ;;
  *"scripts/docker_dev_recovery_build.py"*)
    recovery_build_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_recovery_build.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --process-receipt-sha256 '([0-9a-f]{64})' --owner-sha256 '([0-9a-f]{64})'"
    promotion_pattern=" --promote --candidate-basename '(\.backend-package-candidate-[A-Za-z0-9._-]+)' --candidate-receipt-sha256 '([0-9a-f]{64})' --current-receipt-sha256 '([0-9a-f]{64})' --provenance-sha256 '([0-9a-f]{64})'"
    superseded_pattern=" --superseded-candidate-basename '(\.backend-package-candidate-[A-Za-z0-9._-]+)' --superseded-marker-sha256 '([0-9a-f]{64})' --superseded-receipt-sha256 '([0-9a-f]{64})' --superseded-make-attempt-sha256 '([0-9a-f]{64})'"
    resume_authority_pattern=" --resume-attempt '([0-9a-f]{32})' --resume-terminal-sha256 '([0-9a-f]{64})'"
    succeeded_proof_pattern=" --succeeded-worker-proof '(/opt/fullmag/control/verification/[A-Za-z0-9_./-]+)' --succeeded-worker-proof-sha256 '([0-9a-f]{64})'"
    claimed_build_pattern="( --claimed-build-pin '(verification/claimed-interruption/[0-9a-f]{32}/build-pin\\.json)' --claimed-build-pin-sha256 '([0-9a-f]{64})')?"
    recovery_pattern="${recovery_build_pattern}((${promotion_pattern})|(${superseded_pattern}))?(${resume_authority_pattern})?( --diagnostic-api-only)?${claimed_build_pattern}(${succeeded_proof_pattern})?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${recovery_pattern} ]]; then
      echo "[fullmag just] invalid repair build/promotion recipe" >&2
      exit 2
    fi
    recovery_args=(--source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}"
      --image-id "${BASH_REMATCH[3]}" --process-receipt-sha256 "${BASH_REMATCH[4]}" --owner-sha256 "${BASH_REMATCH[5]}")
    if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
      recovery_args+=(--promote --candidate-basename "${BASH_REMATCH[8]}"
        --candidate-receipt-sha256 "${BASH_REMATCH[9]}" --current-receipt-sha256 "${BASH_REMATCH[10]}"
        --provenance-sha256 "${BASH_REMATCH[11]}")
    elif [[ -n "${BASH_REMATCH[12]:-}" ]]; then
      recovery_args+=(--superseded-candidate-basename "${BASH_REMATCH[13]}"
        --superseded-marker-sha256 "${BASH_REMATCH[14]}" --superseded-receipt-sha256 "${BASH_REMATCH[15]}"
        --superseded-make-attempt-sha256 "${BASH_REMATCH[16]}")
    fi
    if [[ -n "${BASH_REMATCH[17]:-}" ]]; then
      recovery_args+=(--resume-attempt "${BASH_REMATCH[18]}" --resume-terminal-sha256 "${BASH_REMATCH[19]}")
    fi
    if [[ -n "${BASH_REMATCH[20]:-}" ]]; then
      if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
        echo "[fullmag just] diagnostic API mode cannot promote a package" >&2
        exit 2
      fi
      recovery_args+=(--diagnostic-api-only)
    fi
    if [[ -n "${BASH_REMATCH[21]:-}" ]]; then
      if [[ -z "${BASH_REMATCH[20]:-}" ]]; then
        echo "[fullmag just] claimed build requires diagnostic-only mode" >&2
        exit 2
      fi
      recovery_args+=(--claimed-build-pin "${BASH_REMATCH[22]}" --claimed-build-pin-sha256 "${BASH_REMATCH[23]}")
    fi
    if [[ -n "${BASH_REMATCH[24]:-}" ]]; then
      if [[ -z "${BASH_REMATCH[20]:-}" || -n "${BASH_REMATCH[7]:-}" || -n "${BASH_REMATCH[21]:-}" ]]; then
        echo "[fullmag just] succeeded-worker proof requires separate diagnostic build-only mode" >&2
        exit 2
      fi
      recovery_args+=(--succeeded-worker-proof "${BASH_REMATCH[25]}"
        --succeeded-worker-proof-sha256 "${BASH_REMATCH[26]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_recovery_build.py" "${recovery_args[@]}"
    ;;
  *"scripts/docker_linux_native_readmission.py"*)
    readmission_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_linux_native_readmission.py\" --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${readmission_pattern} ]]; then
      echo "[fullmag just] invalid Linux storage readmission recipe" >&2
      exit 2
    fi
    readmission_args=(--request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
      --source-root "${BASH_REMATCH[3]}" --image-id "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then readmission_args+=(--apply); fi
    exec "${python_cmd}" -B "${script_dir}/docker_linux_native_readmission.py" "${readmission_args[@]}"
    ;;
  *"scripts/docker_volume_frontend_refresh_reconcile.py"*)
    frontend_completion_prepare_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_frontend_refresh_reconcile.py\" --prepare --attempt '([0-9a-f]{32})' --base-attempt '([0-9a-f]{32})' --source-root '(/[^']+)' --port '([0-9]{4,5})'[[:space:]]*$"
    frontend_completion_apply_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_frontend_refresh_reconcile.py\" --apply --request '(verification/frontend-refresh-completion/[0-9a-f]{64}/request.json)' --request-sha256 '([0-9a-f]{64})' --source-root '(/[^']+)'[[:space:]]*$"
    if [[ "${recipe}" =~ ${frontend_completion_prepare_pattern} ]]; then
      frontend_completion_args=(--prepare --attempt "${BASH_REMATCH[1]}" --base-attempt "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
    elif [[ "${recipe}" =~ ${frontend_completion_apply_pattern} ]]; then
      frontend_completion_args=(--apply --request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}")
    else
      echo "[fullmag just] invalid frontend refresh completion recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_frontend_refresh_reconcile.py" "${frontend_completion_args[@]}"
    ;;
  *"scripts/docker_orphaned_lease.py"*)
    orphaned_lease_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_orphaned_lease.py\" --source-root '([^']+)' --attempt '([0-9a-f]{32})'( --helper-image '(sha256:[0-9a-f]{64})')?( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${orphaned_lease_pattern} ]]; then
      echo "[fullmag just] invalid orphaned lease recipe" >&2
      exit 2
    fi
    orphaned_lease_args=(--source-root "${BASH_REMATCH[1]}" --attempt "${BASH_REMATCH[2]}")
    if [[ -n "${BASH_REMATCH[3]:-}" ]]; then orphaned_lease_args+=(--helper-image "${BASH_REMATCH[4]}"); fi
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then orphaned_lease_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[6]}"); fi
    exec "${python_cmd}" -B "${script_dir}/docker_orphaned_lease.py" "${orphaned_lease_args[@]}"
    ;;
  *"scripts/docker_volume_idle_restart_interrupted.py"*)
    idle_interrupted_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_idle_restart_interrupted.py\" --source-root '(/[^']+)' --attempt '([0-9a-f]{32})' --receipt-sha256 '([0-9a-f]{64})'( --stopped-drain-sha256 '([0-9a-f]{64})')?( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "$recipe" =~ $idle_interrupted_pattern || "${BASH_REMATCH[1]}" != "$repo_root" ]]; then
      echo "[fullmag just] invalid interrupted idle restart recipe or source checkout" >&2
      exit 2
    fi
    idle_interrupted_args=(--source-root "$repo_root" --attempt "${BASH_REMATCH[2]}"
      --receipt-sha256 "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      idle_interrupted_args+=(--stopped-drain-sha256 "${BASH_REMATCH[5]}")
    fi
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      idle_interrupted_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[7]}")
    fi
    exec "$python_cmd" -B "$script_dir/docker_volume_idle_restart_interrupted.py" "${idle_interrupted_args[@]}"
    ;;
  *"scripts/docker_volume_verification_interrupted.py"*" --interrupted-microlab "*)
    verification_interrupted_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_verification_interrupted.py\" --interrupted-microlab --source-root '([^']+)' --attempt '([0-9a-f]{32})' --receipt-sha256 '([0-9a-f]{64})' --helper-id '([0-9a-f]{64})' --backend-id '([0-9a-f]{64})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${verification_interrupted_pattern} ]]; then
      echo "[fullmag just] invalid interrupted MicroLab verification recipe" >&2
      exit 2
    fi
    verification_interrupted_args=(--interrupted-microlab --source-root "${BASH_REMATCH[1]}"
      --attempt "${BASH_REMATCH[2]}" --receipt-sha256 "${BASH_REMATCH[3]}"
      --helper-id "${BASH_REMATCH[4]}" --backend-id "${BASH_REMATCH[5]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      verification_interrupted_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[7]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_verification_interrupted.py" "${verification_interrupted_args[@]}"
    ;;
  *"scripts/docker_volume_verification_interrupted.py"*" --timed-out-microlab "*)
    verification_interrupted_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_verification_interrupted.py\" --timed-out-microlab --source-root '([^']+)' --attempt '([0-9a-f]{32})' --receipt-sha256 '([0-9a-f]{64})' --helper-id '([0-9a-f]{64})' --backend-id '([0-9a-f]{64})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${verification_interrupted_pattern} ]]; then
      echo "[fullmag just] invalid timed-out MicroLab verification recipe" >&2
      exit 2
    fi
    verification_interrupted_args=(--timed-out-microlab --source-root "${BASH_REMATCH[1]}"
      --attempt "${BASH_REMATCH[2]}" --receipt-sha256 "${BASH_REMATCH[3]}"
      --helper-id "${BASH_REMATCH[4]}" --backend-id "${BASH_REMATCH[5]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      verification_interrupted_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[7]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_verification_interrupted.py" "${verification_interrupted_args[@]}"
    ;;
  *"scripts/docker_volume_verification_interrupted.py"*)
    verification_interrupted_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_verification_interrupted.py\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --receipt-sha256 '([0-9a-f]{64})' --active-sha256 '([0-9a-f]{64})' --development-attempt '([0-9a-f]{32})' --development-terminal-sha256 '([0-9a-f]{64})' --compose-sha256 '([0-9a-f]{64})' --engine-id '([0-9a-f-]{36})' --boot-id '([0-9a-f-]{36})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${verification_interrupted_pattern} ]]; then
      echo "[fullmag just] invalid interrupted source-verification reconciliation recipe" >&2
      exit 2
    fi
    verification_interrupted_args=(--source-root "${BASH_REMATCH[1]}" --attempt "${BASH_REMATCH[2]}"
      --receipt-sha256 "${BASH_REMATCH[3]}" --active-sha256 "${BASH_REMATCH[4]}"
      --development-attempt "${BASH_REMATCH[5]}" --development-terminal-sha256 "${BASH_REMATCH[6]}"
      --compose-sha256 "${BASH_REMATCH[7]}" --engine-id "${BASH_REMATCH[8]}" --boot-id "${BASH_REMATCH[9]}")
    if [[ -n "${BASH_REMATCH[10]:-}" ]]; then
      verification_interrupted_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[11]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_verification_interrupted.py" "${verification_interrupted_args[@]}"
    ;;
  *"scripts/docker_volume_resume_preflight_recovery.py"*)
    resume_preflight_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_resume_preflight_recovery.py\" --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})' --source-root '(/[^']+)'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${resume_preflight_pattern} ]]; then
      echo "[fullmag just] invalid resume preflight recovery recipe" >&2
      exit 2
    fi
    resume_preflight_args=(--request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
      --source-root "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      resume_preflight_args+=(--apply)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_resume_preflight_recovery.py" "${resume_preflight_args[@]}"
    ;;
  *"scripts/docker_volume_development_interrupted.py"*)
    development_reconcile_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_development_interrupted.py\" --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})' --source-root '([^']+)'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${development_reconcile_pattern} ]]; then
      echo "[fullmag just] invalid development reconciliation recipe" >&2
      exit 2
    fi
    development_reconcile_args=(--request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
      --source-root "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      development_reconcile_args+=(--apply)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_development_interrupted.py" "${development_reconcile_args[@]}"
    ;;
  *"scripts/docker_volume_toolchain_reconcile.py"*)
    toolchain_reconcile_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_toolchain_reconcile.py\" --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})' --source-root '([^']+)'( --preview)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${toolchain_reconcile_pattern} ]]; then
      echo "[fullmag just] invalid toolchain reconciliation recipe" >&2
      exit 2
    fi
    toolchain_reconcile_args=(--request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
      --source-root "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      toolchain_reconcile_args+=(--preview)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_toolchain_reconcile.py" "${toolchain_reconcile_args[@]}"
    ;;
  *"scripts/docker_volume_reconcile.py"*)
    volume_reconcile_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_reconcile.py\" --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'( --preview| --preview-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${volume_reconcile_pattern} ]]; then
      echo "[fullmag just] invalid iteration reconciliation recipe" >&2
      exit 2
    fi
    volume_reconcile_args=(--request "${BASH_REMATCH[1]}" --request-sha256 "${BASH_REMATCH[2]}"
      --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      volume_reconcile_args+=(--preview-sha256 "${BASH_REMATCH[6]}")
    elif [[ -n "${BASH_REMATCH[5]:-}" ]]; then
      volume_reconcile_args+=(--preview)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_reconcile.py" "${volume_reconcile_args[@]}"
    ;;
  *"scripts/docker_dev_release_unknown_activation.py"*)
    # Operator release of one proven pre-mutation lease; no build or heavy slot.
    release_unknown_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_release_unknown_activation.py\" --repo-root \"[^\"]+\" --source-root '[^']+' --activation '[0-9a-f]{32}'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${release_unknown_pattern} ]]; then
      echo "[fullmag just] invalid unknown activation release recipe" >&2
      exit 2
    fi
    exec "${bash_executable}" -euo pipefail -c "${recipe}"
    ;;
  *"scripts/docker_activation_history.py"*)
    history_pattern="^[^[:space:]]+ \"([^\"]+)\" --repo-root \"([^\"]+)\" --source-root '([^']+)' --activation '([0-9a-f]{32})'( --rejected-no-run)?( --apply --plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${history_pattern} ]]; then
      echo "[fullmag just] invalid activation history recipe" >&2
      exit 2
    fi
    history_args=(--repo-root "${BASH_REMATCH[2]}" --source-root "${BASH_REMATCH[3]}" --activation "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
      history_args+=(--rejected-no-run)
    fi
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      history_args+=(--apply --plan-sha256 "${BASH_REMATCH[7]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_activation_history.py" "${history_args[@]}"
    ;;
  *"scripts/docker_volume_checks.py"*)
    volume_checks_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_checks.py\" --source-root '([^']+)'( --scope '(all|woodpile-meshing-contracts|woodpile-quadratic-geometry|woodpile-quadratic-geometry-rust|woodpile-ledger-contracts|woodpile-rust-contracts|woodpile-relaxation-contracts|frontend-woodpile|woodpile-qualify-[A-Za-z0-9.-]+|woodpile-convergence-cpu|woodpile-convergence-gpu|woodpile-r3-R1-static|woodpile-r3-R1-rf|woodpile-r3-R2-rf|woodpile-r3-R2-200mT-0deg|woodpile-r3-R2-200mT-45deg|woodpile-r3-R2-800mT-0deg|woodpile-r3-R2-800mT-45deg|fem-lagrange-cpu-sweep-contracts|fdm-cuda-prescribed-mel|fdm-cuda-single-layer|fdm-cuda-relax-stop|static-field-probes|authoring-contracts|microlab-runner-contracts|fmr-sweep-contracts|fmr-native-contracts|fmr-operator-contracts|analyze-model-contracts|bdmm-contracts|frontend-bdmm|magnetoelastic-contracts|magnetoelastic-native-contracts|time-expression-contracts|live-observation-contracts|magnetic-textures-contracts|storage-integrity|storage-lifecycle|storage-p[0-4]|accepted-runtime-ownership-contracts|gpu-temperature-contracts|material-library-contracts|material-library-python-contracts|frontend-materials|frontend-materials-full|frontend-microlab-profile|frontend-fmr|gsg-preparation|source-capture|activation-history|frontend-import|frontend-magnetic-textures|frontend-antenna|frontend-field-map|frontend-field-map-source|frontend-airbox|frontend-camera|frontend-visualization|frontend-tools|field-only|frontend-telemetry-source|frontend-analyze|frontend-performance-source|frontend-performance)')?( --oracle-wheel '([^']+)')?[[:space:]]*$"
    volume_offline_checks_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_checks.py\" --source-root '([^']+)' --offline --modules '(test_[A-Za-z0-9_]+)'[[:space:]]*$"
    if [[ "${recipe}" =~ ${volume_offline_checks_pattern} ]]; then
      volume_checks_args=(--source-root "${BASH_REMATCH[1]}" --offline --modules "${BASH_REMATCH[2]}")
    elif [[ "${recipe}" =~ ${volume_checks_pattern} ]]; then
      volume_checks_args=(--source-root "${BASH_REMATCH[1]}" --scope "${BASH_REMATCH[3]:-all}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
        volume_checks_args+=(--oracle-wheel "${BASH_REMATCH[5]}")
      fi
    else
      echo "[fullmag just] invalid volume DEV checks recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_checks.py" "${volume_checks_args[@]}"
    ;;
  *"scripts/docker_candidate_recovery.py"*)
    candidate_recovery_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_candidate_recovery.py\" --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --request '([a-zA-Z0-9_./-]+)' --request-sha256 '([0-9a-f]{64})'( --apply)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${candidate_recovery_pattern} ]]; then
      echo "[fullmag just] invalid managed package recovery recipe" >&2
      exit 2
    fi
    candidate_recovery_args=(--source-root "${BASH_REMATCH[1]}" --backend-container-id "${BASH_REMATCH[2]}" --image-id "${BASH_REMATCH[3]}" --request "${BASH_REMATCH[4]}" --request-sha256 "${BASH_REMATCH[5]}")
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      candidate_recovery_args+=(--apply)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_candidate_recovery.py" "${candidate_recovery_args[@]}"
    ;;
  *"scripts/docker_dev_browser_qa.py"*)
    # Browser proof owns its resolver, Compose project, BuildControl lease,
    # and image pull; do not create compatibility links or enter the generic
    # host runner before it can authenticate the selected volume DEV group.
    browser_qa_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_browser_qa.py\" --repo-root \"[^\"]+\"[[:space:]]+(--source-root '([^']+)'[[:space:]]+)?(--port '([0-9]{1,5})'[[:space:]]+)?--timeout '([0-9]{2,3})'[[:space:]]+--pull-timeout '([0-9]{2,4})'([[:space:]]+--browser-image '([^']+)')?([[:space:]]+--saved-playback-item-id '([0-9]{1,20})')?([[:space:]]+--study-stage-rerun (stage-b|study|material-stage-a|fdm-cell-study|texture-stage-b|texture-study))?([[:space:]]+--resume-fdm-grid-attempt '([0-9a-f]{32})')?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${browser_qa_pattern} ]]; then
      echo "[fullmag just] invalid managed Docker DEV browser QA recipe" >&2
      exit 2
    fi
    if [[ -n "${BASH_REMATCH[14]:-}" && ( -n "${BASH_REMATCH[12]:-}" || -n "${BASH_REMATCH[10]:-}" ) ]]; then
      echo "[fullmag just] grid resume cannot be combined with another browser scenario" >&2
      exit 2
    fi
    browser_qa_args=(--repo-root "${repo_root}")
    if [[ -n "${BASH_REMATCH[2]:-}" ]]; then
      browser_qa_args+=(--source-root "${BASH_REMATCH[2]}")
    fi
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      browser_qa_args+=(--port "${BASH_REMATCH[4]}")
    fi
    browser_qa_args+=(--timeout "${BASH_REMATCH[5]}" --pull-timeout "${BASH_REMATCH[6]}")
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
      browser_qa_args+=(--browser-image "${BASH_REMATCH[8]}")
    fi
    if [[ -n "${BASH_REMATCH[10]:-}" ]]; then
      browser_qa_args+=(--saved-playback-item-id "${BASH_REMATCH[10]}")
    fi
    if [[ -n "${BASH_REMATCH[12]:-}" ]]; then
      browser_qa_args+=(--study-stage-rerun "${BASH_REMATCH[12]}")
    fi
    if [[ -n "${BASH_REMATCH[14]:-}" ]]; then
      browser_qa_args+=(--resume-fdm-grid-attempt "${BASH_REMATCH[14]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_browser_qa.py" "${browser_qa_args[@]}"
    ;;
  *"scripts/docker_dev_mpi.py"*)
    # MPI batch runner owns its resolver, Compose project discovery, and
    # read-only control-volume verification; do not create host compatibility
    # links or enter the generic linux-host storage wrapper.
    mpi_script_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev_mpi.py\" --repo-root \"[^\"]+\"[[:space:]]+--np '([0-9]{1,4})'[[:space:]]+--script '([^']+)'([[:space:]]+--source-root '([^']+)')?([[:space:]]+--port '([0-9]{1,5})')?([[:space:]]+--output-group '([A-Za-z0-9][A-Za-z0-9_.-]{0,95})'[[:space:]]+--bind-to 'none'([[:space:]]+--nonlinear-cuda-trace)?)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${mpi_script_pattern} ]]; then
      echo "[fullmag just] invalid managed Docker DEV MPI script recipe" >&2
      exit 2
    fi
    mpi_script_args=(--repo-root "${repo_root}" --np "${BASH_REMATCH[1]}" --script "${BASH_REMATCH[2]}")
    if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
      mpi_script_args+=(--source-root "${BASH_REMATCH[4]}")
    fi
    if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
      mpi_script_args+=(--port "${BASH_REMATCH[6]}")
    fi
    if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
      mpi_script_args+=(--output-group "${BASH_REMATCH[8]}" --bind-to none)
      if [[ -n "${BASH_REMATCH[9]:-}" ]]; then
        mpi_script_args+=(--nonlinear-cuda-trace)
      fi
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev_mpi.py" "${mpi_script_args[@]}"
    ;;
  *"scripts/docker_volume_api_exit_stop.py"*)
    api_exit_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_volume_api_exit_stop.py\" --repo-root \"[^\"]+\" --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --port '([0-9]{1,5})' --backend-container-id '([0-9a-f]{64})' --frontend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --process-receipt-sha256 '([0-9a-f]{64})'( --preview| --apply --plan-sha256 '([0-9a-f]{64})')[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${api_exit_stop_pattern} ]]; then
      echo "[fullmag just] invalid managed API-exit stop recipe" >&2
      exit 2
    fi
    api_exit_stop_args=(--repo-root "${repo_root}" --source-root "${BASH_REMATCH[1]}"
      --attempt "${BASH_REMATCH[2]}" --config-sha256 "${BASH_REMATCH[3]}"
      --port "${BASH_REMATCH[4]}" --backend-container-id "${BASH_REMATCH[5]}"
      --frontend-container-id "${BASH_REMATCH[6]}" --image-id "${BASH_REMATCH[7]}"
      --process-receipt-sha256 "${BASH_REMATCH[8]}")
    if [[ "${BASH_REMATCH[9]}" == " --preview" ]]; then
      api_exit_stop_args+=(--preview)
    else
      api_exit_stop_args+=(--apply --plan-sha256 "${BASH_REMATCH[10]}")
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_volume_api_exit_stop.py" "${api_exit_stop_args[@]}"
    ;;
  *"scripts/microlab_device.py"*)
    device_pattern="^[^[:space:]]+ -B \"[^\"]+/scripts/microlab_device.py\" (login|forget)[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${device_pattern} ]]; then
      echo "[fullmag just] invalid MicroLab device command" >&2
      exit 2
    fi
    exec "${python_cmd}" -B "${script_dir}/microlab_device.py" "${BASH_REMATCH[1]}"
    ;;
  *"scripts/docker_dev.py"*" stop-diagnostic-volume "*)
    diagnostic_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" stop-diagnostic-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'( --resume-attempt '([0-9a-f]{32})')?( --preview)?[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${diagnostic_stop_pattern} ]]; then
      echo "[fullmag just] invalid diagnostic stop recipe" >&2
      exit 2
    fi
    diagnostic_stop_args=(--repo-root "${repo_root}" stop-diagnostic-volume --attempt "${BASH_REMATCH[1]}"
      --config-sha256 "${BASH_REMATCH[2]}" --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
      diagnostic_stop_args+=(--resume-attempt "${BASH_REMATCH[6]}")
    fi
    if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
      diagnostic_stop_args+=(--preview)
    fi
    exec "${python_cmd}" -B "${script_dir}/docker_dev.py" "${diagnostic_stop_args[@]}"
    ;;
  *"scripts/docker_dev.py"*" stop-unadmitted "*)
    volume_stop_unadmitted_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" stop-unadmitted --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --backend-container-id '([0-9a-f]{64})' --frontend-container-id '([0-9a-f]{64})' --image-id '(sha256:[0-9a-f]{64})' --failure-marker-sha256 '([0-9a-f]{64})' --process-receipt-sha256 '([0-9a-f]{64})' --source-sha256 '([0-9a-f]{64})' --request-id '([^']+)' --session-id '([^']+)'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${volume_stop_unadmitted_pattern} ]]; then
      echo "[fullmag just] invalid unadmitted startup stop recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/docker_dev.py" --repo-root "${repo_root}" stop-unadmitted \
      --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}" \
      --source-root "${BASH_REMATCH[3]}" --backend-container-id "${BASH_REMATCH[4]}" \
      --frontend-container-id "${BASH_REMATCH[5]}" --image-id "${BASH_REMATCH[6]}" \
      --failure-marker-sha256 "${BASH_REMATCH[7]}" --process-receipt-sha256 "${BASH_REMATCH[8]}" \
      --source-sha256 "${BASH_REMATCH[9]}" --request-id "${BASH_REMATCH[10]}" \
      --session-id "${BASH_REMATCH[11]}"
    ;;
  *"scripts/fullmag_console.py"*)
    fullmag_console_pattern="^[^[:space:]]+ \"[^\"]+/scripts/fullmag_console.py\" --repo-root \"[^\"]+\" --mode-or-source '([^']+)' --source-or-script '([^']+)' --script '([^']*)'( --port '([^']+)')? --gpu-access '(auto|required|disabled)'[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${fullmag_console_pattern} ]]; then
      echo "[fullmag just] invalid fullmag console recipe" >&2
      exit 2
    fi
    fullmag_console_args=(--repo-root "${repo_root}" --mode-or-source "${BASH_REMATCH[1]}"
      --source-or-script "${BASH_REMATCH[2]}" --script "${BASH_REMATCH[3]}")
    if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
      fullmag_console_args+=(--port "${BASH_REMATCH[5]}")
    fi
    fullmag_console_args+=(--gpu-access "${BASH_REMATCH[6]}")
    exec "${python_cmd}" -B "${script_dir}/fullmag_console.py" "${fullmag_console_args[@]}"
    ;;
  *"scripts/docker_dev.py"*)
    docker_dev_preowner_probe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" stop-preowner-probe-volume --attempt '([0-9a-f]{32})' --(resume|iteration)-attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --image-id '(sha256:[0-9a-f]{64})' --port '([0-9]{4,5})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_build_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" build --gpu-access '(auto|required|disabled)'( --source-root '([^']+)')?[[:space:]]*$"
    docker_dev_up_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" up[ ]+(--port '([0-9]{4,5})'[ ]+)?--gpu-access '(auto|required|disabled)'( --source-root '([^']+)')?( --script '([^']+)')?([[:space:]]+--native-contract '(fem-demag-poisson|fem-cuda-bb-exchange-mass|fem-cuda-mapped-exchange|fem-k0-modal-gpu-adapter-scale|fem-cuda-oersted-vector-potential|fem-cpu-nonlinear|fem-gpu-nonlinear|llg-cpu-cuda|fem-cudss-poisson-budget|fdm-distributed-demag-fft|cpu-mpi)')?([[:space:]]+--network-subnet '([0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}/[0-9]{1,2})')?([[:space:]]+--mcp-profile '(off|observer\.v1)')?([[:space:]]+--mcp-wire-profile '(modern-2026|dual-legacy-2025)')?[[:space:]]*$"
    docker_dev_codegen_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" codegen-openapi( --source-root '([^']+)')?[[:space:]]*$"
    docker_dev_mcp_check_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" mcp-check --source-root '([^']+)' --case '(P0[0-9]|P1[0-9]|P20)'[[:space:]]*$"
    docker_dev_mcp_grant_preview_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" mcp-grant-preview --source-root '([^']+)' (--session-id '([^[:space:]'\"\`$;\\|&<>()]+)'|--session-id-b64 '([A-Za-z0-9_-]{1,512})')([[:space:]]+--principal-id '([^']+)')?([[:space:]]+--ttl-seconds '([0-9]{1,5})')?([[:space:]]+--permissions '([a-z0-9.,_-]+)')?[[:space:]]*$"
    docker_dev_mcp_grant_issue_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" mcp-grant-issue --source-root '([^']+)' (--session-id '([^[:space:]'\"\`$;\\|&<>()]+)'|--session-id-b64 '([A-Za-z0-9_-]{1,512})') --principal-id '([^']+)' --expected-api-instance-id '([^']+)' (--expected-session-epoch '([^[:space:]'\"\`$;\\|&<>()]+)'|--expected-session-epoch-b64 '([A-Za-z0-9_-]{1,512})') (--expected-request-scope-epoch '([^[:space:]'\"\`$;\\|&<>()]+)'|--expected-request-scope-epoch-b64 '([A-Za-z0-9_-]{1,512})') --token-out-file '([^']+)'([[:space:]]+--preview-id '([^']+)')?([[:space:]]+--ttl-seconds '([0-9]{1,5})')?([[:space:]]+--permissions '([a-z0-9.,_-]+)')?[[:space:]]*$"
    docker_dev_mcp_grant_list_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" mcp-grant-list --source-root '([^']+)'[[:space:]]*$"
    docker_dev_mcp_grant_revoke_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" mcp-grant-revoke --source-root '([^']+)'( --grant-id '([^']+)'| --all)[[:space:]]*$"
    docker_dev_recreate_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate --direct-development --run-receipt '([^']+)' --previous-config-sha256 '([0-9a-f]{64})' --gpu-access '(auto|required|disabled)'[ ]+(--source-root '([^']+)'[ ]+)?--port '([0-9]{4,5})'[[:space:]]*$"
    docker_dev_recovery_build_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" resume-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --restart-backend --build-for-recovery '(verification/[A-Za-z0-9._/-]+\\.json)' --build-for-recovery-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_resume_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" resume-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'( --restart-backend)?( --prestart-reconciliation '([0-9a-f]{32})' --prestart-reconciliation-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_discover_script_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" script --script '([^']+)'( --source-root '([^']+)')?( --port '([0-9]{4,5})')?( --request-id '([^']+)')?[[:space:]]*$"
    docker_dev_pinned_run_script_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" run-script --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --script '([^']+)'( --request-id '([^']+)')?[[:space:]]*$"
    docker_dev_run_script_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" run-script --script '([^']+)'([[:space:]]+--port '([0-9]{4,5})')?([[:space:]]+--source-root '([^']+)')?[[:space:]]*$"
    docker_dev_activate_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" activate-script --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --script '([^']+)'( --request-id '([^']+)')?[[:space:]]*$"
    docker_dev_volume_recreate_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'([[:space:]]+--recovery-authorization '([^']+)')?([[:space:]]+--fresh-state)?([[:space:]]+--completed-recreation-attempt '([0-9a-f]{32})'[[:space:]]+--completed-recreation-sha256 '([0-9a-f]{64})')?([[:space:]]+--drained-successor-proof '([a-zA-Z0-9_./-]+)'[[:space:]]+--drained-successor-proof-sha256 '([0-9a-f]{64})')?([[:space:]]+--terminal-observation-proof '([a-zA-Z0-9_./-]+)'[[:space:]]+--terminal-observation-proof-sha256 '([0-9a-f]{64})')?([[:space:]]+--prepared-quarantine-sha256 '([0-9a-f]{64})')?([[:space:]]+--abandoned-diagnostic-proof '(verification/[a-zA-Z0-9_./-]+)'[[:space:]]+--abandoned-diagnostic-proof-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_pending_recovery_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --pending-recovery-successor '([a-zA-Z0-9_./-]+)' --pending-recovery-successor-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_resume_recreation_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --resume-recreation '([0-9a-f]{32})'[[:space:]]*$"
    docker_dev_frontend_refresh_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" refresh-frontend-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'( --frontend-frozen-resume '([0-9a-f]{32})' --frontend-frozen-resume-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_idle_restart_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" restart-idle-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})'( --saved-authoring-checkpoint '([a-zA-Z0-9_./-]+)' --saved-authoring-checkpoint-sha256 '([0-9a-f]{64})')?( --stop-only)?( --allow-prepared-session)?[[:space:]]*$"
    docker_dev_prelaunch_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" restart-idle-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --stop-only --quiesce-api --capture-prelaunch-failure[[:space:]]*$"
    docker_dev_terminal_capture_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" restart-idle-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --stop-only --allow-prepared-session --capture-terminal-observation[[:space:]]*$"
    docker_dev_terminal_continue_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --completed-recreation-attempt '([0-9a-f]{32})' --completed-recreation-sha256 '([0-9a-f]{64})' --failed-terminal-start-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_terminal_restore_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --terminal-observation-stop '([0-9a-f]{32})'[[:space:]]*$"
    docker_dev_native_terminal_stop_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" restart-idle-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --stop-only --quiesce-api --capture-native-terminal[[:space:]]*$"
    docker_dev_prelaunch_fresh_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --fresh-state --prelaunch-failure-stop '([0-9a-f]{32})' --prelaunch-failure-stop-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_native_terminal_fresh_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --fresh-state --native-terminal-stop '([0-9a-f]{32})' --native-terminal-stop-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_cache_maintenance_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" maintain-cache --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)'[[:space:]]*$"
    docker_dev_package_trial_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" measure-package --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --profile '(baseline-v1|candidate-zlib-v1)'[[:space:]]*$"
    docker_dev_interrupted_fresh_archive_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" resume-interrupted-fresh-archive --prior-attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '(/[^']+)' --recreation-attempt '([0-9a-f]{32})' --unknown-receipt-sha256 '([0-9a-f]{64})' --helper-container-id '([0-9a-f]{64})' --helper-image '([^[:space:]']+@sha256:[0-9a-f]{64}|sha256:[0-9a-f]{64})' --engine-id '([^']+)'( --prepared-quarantine-sha256 '([0-9a-f]{64})' --prepared-archive-terminal-sha256 '([0-9a-f]{64})')?( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_cold_quarantine_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" quarantine-failed-bootstrap --source-root '([^']+)' --operation-attempt '([0-9a-f]{32})' --recovery-id '([0-9a-f]{32})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_failed_diag_quarantine_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" quarantine-failed-diagnostic --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --recovery-id '([0-9a-f]{32})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_retire_stopped_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --fresh-state --retire-only[[:space:]]*$"
    docker_dev_completed_cache_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" reconcile-completed-cache --registry '([^']+)' --volume '(fullmag-backend-v2-[0-9a-f]{24}-package)' --recovery-id '([0-9a-f]{32})'( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_readonly_archive_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" recreate-volume --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --source-root '([^']+)' --port '([0-9]{4,5})' --readonly-result-archive-request '(readonly-results/[0-9a-f]{64}/request[.]json)' --readonly-result-archive-request-sha256 '([0-9a-f]{64})'[[:space:]]*$"
    docker_dev_offline_reconcile_pattern="^[^[:space:]]+ \"[^\"]+/scripts/docker_dev.py\" --repo-root \"[^\"]+\" reconcile-offline-volume --source-root '([^']+)' --attempt '([0-9a-f]{32})' --config-sha256 '([0-9a-f]{64})' --operation-attempt '([0-9a-f]{32})' --port '([0-9]{4,5})'( --stopped-ready-owner)?( --apply --expected-plan-sha256 '([0-9a-f]{64})')?[[:space:]]*$"
    docker_dev_args=(--repo-root "${repo_root}")
    if [[ "${recipe}" =~ ${docker_dev_preowner_probe_pattern} ]]; then
      docker_dev_args+=(stop-preowner-probe-volume --attempt "${BASH_REMATCH[1]}"
        "--${BASH_REMATCH[2]}-attempt" "${BASH_REMATCH[3]}" --config-sha256 "${BASH_REMATCH[4]}"
        --source-root "${BASH_REMATCH[5]}" --image-id "${BASH_REMATCH[6]}" --port "${BASH_REMATCH[7]}")
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[9]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_offline_reconcile_pattern} ]]; then
      docker_dev_args+=(reconcile-offline-volume --source-root "${BASH_REMATCH[1]}"
        --attempt "${BASH_REMATCH[2]}" --config-sha256 "${BASH_REMATCH[3]}"
        --operation-attempt "${BASH_REMATCH[4]}" --port "${BASH_REMATCH[5]}")
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
        docker_dev_args+=(--stopped-ready-owner)
      fi
      if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[8]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_readonly_archive_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --readonly-result-archive-request "${BASH_REMATCH[5]}" --readonly-result-archive-request-sha256 "${BASH_REMATCH[6]}")
    elif [[ "${recipe}" =~ ${docker_dev_completed_cache_pattern} ]]; then
      docker_dev_args+=(reconcile-completed-cache --registry "${BASH_REMATCH[1]}"
        --volume "${BASH_REMATCH[2]}" --recovery-id "${BASH_REMATCH[3]}")
      if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[5]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_cold_quarantine_pattern} ]]; then
      docker_dev_args+=(quarantine-failed-bootstrap --source-root "${BASH_REMATCH[1]}"
        --operation-attempt "${BASH_REMATCH[2]}" --recovery-id "${BASH_REMATCH[3]}")
      if [[ -n "${BASH_REMATCH[4]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[5]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_failed_diag_quarantine_pattern} ]]; then
      docker_dev_args+=(quarantine-failed-diagnostic --source-root "${BASH_REMATCH[1]}"
        --attempt "${BASH_REMATCH[2]}" --config-sha256 "${BASH_REMATCH[3]}"
        --recovery-id "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[6]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_retire_stopped_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}" --fresh-state --retire-only)
    # The engine ID bound is checked outside the regex: MSYS bash (Git for
    # Windows) rejects repetition counts above 255 and fails every recipe.
    elif [[ "${recipe}" =~ ${docker_dev_interrupted_fresh_archive_pattern} ]] &&
      (( ${#BASH_REMATCH[8]} <= 256 )); then
      docker_dev_args+=(resume-interrupted-fresh-archive --prior-attempt "${BASH_REMATCH[1]}"
        --config-sha256 "${BASH_REMATCH[2]}" --source-root "${BASH_REMATCH[3]}"
        --recreation-attempt "${BASH_REMATCH[4]}" --unknown-receipt-sha256 "${BASH_REMATCH[5]}"
        --helper-container-id "${BASH_REMATCH[6]}" --helper-image "${BASH_REMATCH[7]}"
        --engine-id "${BASH_REMATCH[8]}")
      if [[ -n "${BASH_REMATCH[9]:-}" ]]; then
        docker_dev_args+=(--prepared-quarantine-sha256 "${BASH_REMATCH[10]}" --prepared-archive-terminal-sha256 "${BASH_REMATCH[11]}")
      fi
      if [[ -n "${BASH_REMATCH[12]:-}" ]]; then
        docker_dev_args+=(--apply --expected-plan-sha256 "${BASH_REMATCH[13]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_codegen_pattern} ]]; then
      docker_dev_args+=(codegen-openapi)
      if [[ -n "${BASH_REMATCH[2]:-}" ]]; then
        docker_dev_args+=(--source-root "${BASH_REMATCH[2]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_mcp_check_pattern} ]]; then
      docker_dev_args+=(mcp-check --source-root "${BASH_REMATCH[1]}" --case "${BASH_REMATCH[2]}")
    elif [[ "${recipe}" =~ ${docker_dev_mcp_grant_preview_pattern} ]]; then
      docker_dev_args+=(mcp-grant-preview --source-root "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then
        docker_dev_args+=(--session-id "${BASH_REMATCH[3]}")
      else
        docker_dev_args+=(--session-id-b64 "${BASH_REMATCH[4]}")
      fi
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then docker_dev_args+=(--principal-id "${BASH_REMATCH[6]}"); fi
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then docker_dev_args+=(--ttl-seconds "${BASH_REMATCH[8]}"); fi
      if [[ -n "${BASH_REMATCH[10]:-}" ]]; then docker_dev_args+=(--permissions "${BASH_REMATCH[10]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_mcp_grant_issue_pattern} ]]; then
      docker_dev_args+=(mcp-grant-issue --source-root "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then
        docker_dev_args+=(--session-id "${BASH_REMATCH[3]}")
      else
        docker_dev_args+=(--session-id-b64 "${BASH_REMATCH[4]}")
      fi
      docker_dev_args+=(--principal-id "${BASH_REMATCH[5]}" --expected-api-instance-id "${BASH_REMATCH[6]}")
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
        docker_dev_args+=(--expected-session-epoch "${BASH_REMATCH[8]}")
      else
        docker_dev_args+=(--expected-session-epoch-b64 "${BASH_REMATCH[9]}")
      fi
      if [[ -n "${BASH_REMATCH[11]:-}" ]]; then
        docker_dev_args+=(--expected-request-scope-epoch "${BASH_REMATCH[11]}")
      else
        docker_dev_args+=(--expected-request-scope-epoch-b64 "${BASH_REMATCH[12]}")
      fi
      docker_dev_args+=(--token-out-file "${BASH_REMATCH[13]}")
      if [[ -n "${BASH_REMATCH[15]:-}" ]]; then docker_dev_args+=(--preview-id "${BASH_REMATCH[15]}"); fi
      if [[ -n "${BASH_REMATCH[17]:-}" ]]; then docker_dev_args+=(--ttl-seconds "${BASH_REMATCH[17]}"); fi
      if [[ -n "${BASH_REMATCH[19]:-}" ]]; then docker_dev_args+=(--permissions "${BASH_REMATCH[19]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_mcp_grant_list_pattern} ]]; then
      docker_dev_args+=(mcp-grant-list --source-root "${BASH_REMATCH[1]}")
    elif [[ "${recipe}" =~ ${docker_dev_mcp_grant_revoke_pattern} ]]; then
      docker_dev_args+=(mcp-grant-revoke --source-root "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then
        docker_dev_args+=(--grant-id "${BASH_REMATCH[3]}")
      else
        docker_dev_args+=(--all)
      fi
    elif [[ "${recipe}" =~ ${docker_dev_build_pattern} ]]; then
      docker_dev_args+=(build --gpu-access "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then
        docker_dev_args+=(--source-root "${BASH_REMATCH[3]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_up_pattern} ]]; then
      docker_dev_args+=(up)
      if [[ -n "${BASH_REMATCH[2]:-}" ]]; then docker_dev_args+=(--port "${BASH_REMATCH[2]}"); fi
      docker_dev_args+=(--gpu-access "${BASH_REMATCH[3]}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
        docker_dev_args+=(--source-root "${BASH_REMATCH[5]}")
      fi
      if [[ -n "${BASH_REMATCH[7]:-}" ]]; then
        docker_dev_args+=(--script "${BASH_REMATCH[7]}")
      fi
      if [[ -n "${BASH_REMATCH[9]:-}" ]]; then
        docker_dev_args+=(--native-contract "${BASH_REMATCH[9]}")
      fi
      if [[ -n "${BASH_REMATCH[11]:-}" ]]; then
        docker_dev_args+=(--network-subnet "${BASH_REMATCH[11]}")
      fi
      if [[ -n "${BASH_REMATCH[13]:-}" ]]; then
        docker_dev_args+=(--mcp-profile "${BASH_REMATCH[13]}")
      fi
      if [[ -n "${BASH_REMATCH[15]:-}" ]]; then
        docker_dev_args+=(--mcp-wire-profile "${BASH_REMATCH[15]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_recreate_pattern} ]]; then
      echo "[fullmag just] host-receipt DEV recreation is retired; use docker-dev-resume with a Docker-volume attempt" >&2
      exit 2
    elif [[ "${recipe}" =~ ${docker_dev_discover_script_pattern} ]]; then
      docker_dev_args+=(script --script "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then docker_dev_args+=(--source-root "${BASH_REMATCH[3]}"); fi
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then docker_dev_args+=(--port "${BASH_REMATCH[5]}"); fi
      if [[ -n "${BASH_REMATCH[7]:-}" ]]; then docker_dev_args+=(--request-id "${BASH_REMATCH[7]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_activate_pattern} ]]; then
      docker_dev_args+=(activate-script --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --script "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then docker_dev_args+=(--request-id "${BASH_REMATCH[6]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_pinned_run_script_pattern} ]]; then
      docker_dev_args+=(run-script --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --script "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then docker_dev_args+=(--request-id "${BASH_REMATCH[6]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_run_script_pattern} ]]; then
      docker_dev_args+=(run-script --script "${BASH_REMATCH[1]}")
      if [[ -n "${BASH_REMATCH[3]:-}" ]]; then docker_dev_args+=(--port "${BASH_REMATCH[3]}"); fi
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then docker_dev_args+=(--source-root "${BASH_REMATCH[5]}"); fi
    elif [[ "${recipe}" =~ ${docker_dev_recovery_build_pattern} ]]; then
      docker_dev_args+=(resume-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}" --restart-backend
        --build-for-recovery "${BASH_REMATCH[5]}" --build-for-recovery-sha256 "${BASH_REMATCH[6]}")
    elif [[ "${recipe}" =~ ${docker_dev_resume_pattern} ]]; then
      docker_dev_args+=(resume-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then docker_dev_args+=(--restart-backend); fi
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
        if [[ -z "${BASH_REMATCH[5]:-}" ]]; then
          echo "[fullmag just] prestart reconciliation requires --restart-backend" >&2
          exit 2
        fi
        docker_dev_args+=(--prestart-reconciliation "${BASH_REMATCH[7]}"
          --prestart-reconciliation-sha256 "${BASH_REMATCH[8]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_resume_recreation_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}" --resume-recreation "${BASH_REMATCH[5]}")
    elif [[ "${recipe}" =~ ${docker_dev_terminal_capture_pattern} ]]; then
      docker_dev_args+=(restart-idle-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --stop-only --allow-prepared-session --capture-terminal-observation)
    elif [[ "${recipe}" =~ ${docker_dev_terminal_continue_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --completed-recreation-attempt "${BASH_REMATCH[5]}" --completed-recreation-sha256 "${BASH_REMATCH[6]}"
        --failed-terminal-start-sha256 "${BASH_REMATCH[7]}")
    elif [[ "${recipe}" =~ ${docker_dev_terminal_restore_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --terminal-observation-stop "${BASH_REMATCH[5]}")
    elif [[ "${recipe}" =~ ${docker_dev_native_terminal_stop_pattern} ]]; then
      docker_dev_args+=(restart-idle-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --stop-only --quiesce-api --capture-native-terminal)
    elif [[ "${recipe}" =~ ${docker_dev_native_terminal_fresh_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}" --fresh-state
        --native-terminal-stop "${BASH_REMATCH[5]}" --native-terminal-stop-sha256 "${BASH_REMATCH[6]}")
    elif [[ "${recipe}" =~ ${docker_dev_prelaunch_stop_pattern} ]]; then
      docker_dev_args+=(restart-idle-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --stop-only --quiesce-api --capture-prelaunch-failure)
    elif [[ "${recipe}" =~ ${docker_dev_prelaunch_fresh_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}" --fresh-state
        --prelaunch-failure-stop "${BASH_REMATCH[5]}" --prelaunch-failure-stop-sha256 "${BASH_REMATCH[6]}")
    elif [[ "${recipe}" =~ ${docker_dev_pending_recovery_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}"
        --pending-recovery-successor "${BASH_REMATCH[5]}" --pending-recovery-successor-sha256 "${BASH_REMATCH[6]}")
    elif [[ "${recipe}" =~ ${docker_dev_volume_recreate_pattern} ]]; then
      docker_dev_args+=(recreate-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[6]:-}" ]]; then
        docker_dev_args+=(--recovery-authorization "${BASH_REMATCH[6]}")
      fi
      if [[ -n "${BASH_REMATCH[7]:-}" ]]; then docker_dev_args+=(--fresh-state); fi
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then
        docker_dev_args+=(--completed-recreation-attempt "${BASH_REMATCH[9]}" --completed-recreation-sha256 "${BASH_REMATCH[10]}")
      fi
      if [[ -n "${BASH_REMATCH[11]:-}" ]]; then
        docker_dev_args+=(--drained-successor-proof "${BASH_REMATCH[12]}" --drained-successor-proof-sha256 "${BASH_REMATCH[13]}")
      fi
      if [[ -n "${BASH_REMATCH[14]:-}" ]]; then
        docker_dev_args+=(--terminal-observation-proof "${BASH_REMATCH[15]}" --terminal-observation-proof-sha256 "${BASH_REMATCH[16]}")
      fi
      if [[ -n "${BASH_REMATCH[17]:-}" ]]; then
        if [[ -z "${BASH_REMATCH[7]:-}" ]]; then
          echo "[fullmag just] prepared quarantine requires explicit fresh state" >&2
          exit 2
        fi
        docker_dev_args+=(--prepared-quarantine-sha256 "${BASH_REMATCH[18]}")
      fi
      if [[ -n "${BASH_REMATCH[19]:-}" ]]; then
        if [[ -z "${BASH_REMATCH[7]:-}" || -n "${BASH_REMATCH[6]:-}" || -n "${BASH_REMATCH[8]:-}" || -n "${BASH_REMATCH[11]:-}" || -n "${BASH_REMATCH[14]:-}" || -n "${BASH_REMATCH[17]:-}" ]]; then
          echo "[fullmag just] abandoned diagnostic proof requires separate fresh recreation" >&2
          exit 2
        fi
        docker_dev_args+=(--abandoned-diagnostic-proof "${BASH_REMATCH[20]}" --abandoned-diagnostic-proof-sha256 "${BASH_REMATCH[21]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_frontend_refresh_pattern} ]]; then
      docker_dev_args+=(refresh-frontend-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
        docker_dev_args+=(--frontend-frozen-resume "${BASH_REMATCH[6]}" --frontend-frozen-resume-sha256 "${BASH_REMATCH[7]}")
      fi
    elif [[ "${recipe}" =~ ${docker_dev_package_trial_pattern} ]]; then
      docker_dev_args+=(measure-package --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --profile "${BASH_REMATCH[4]}")
    elif [[ "${recipe}" =~ ${docker_dev_cache_maintenance_pattern} ]]; then
      docker_dev_args+=(maintain-cache --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}")
    elif [[ "${recipe}" =~ ${docker_dev_idle_restart_pattern} ]]; then
      docker_dev_args+=(restart-idle-volume --attempt "${BASH_REMATCH[1]}" --config-sha256 "${BASH_REMATCH[2]}"
        --source-root "${BASH_REMATCH[3]}" --port "${BASH_REMATCH[4]}")
      if [[ -n "${BASH_REMATCH[5]:-}" ]]; then
        docker_dev_args+=(--saved-authoring-checkpoint "${BASH_REMATCH[6]}"
          --saved-authoring-checkpoint-sha256 "${BASH_REMATCH[7]}")
      fi
      if [[ -n "${BASH_REMATCH[8]:-}" ]]; then docker_dev_args+=(--stop-only); fi
      if [[ -n "${BASH_REMATCH[9]:-}" ]]; then docker_dev_args+=(--allow-prepared-session); fi
    else
      echo "[fullmag just] invalid direct Docker development recipe" >&2
      exit 2
    fi
    # docker_dev.py owns its storage preflight, lifecycle receipt, and host
    # heavy-lock admission. Do not wrap this path in the legacy generic build
    # runner, which would create host storage/build-status.json and compatibility
    # target/cache directories before the Docker-only build starts.
    exec "${python_cmd}" "${script_dir}/docker_dev.py" "${docker_dev_args[@]}"
    ;;
  *"scripts/run_managed_boris_nf_v3.py"*)
    boris_common_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf_v3.py\" --repo-root '([^']|'\\\\'')+' run --job-id '([0-9a-f]{32})' --case '(r0|r1|r2)' --previous-runtime-id '([0-9a-f]{32})?'$"
    if [[ "${recipe}" =~ ${boris_common_start_pattern} ]]; then
      boris_common_job="${BASH_REMATCH[2]}"
      boris_common_case="${BASH_REMATCH[3]}"
      boris_common_previous="${BASH_REMATCH[4]}"
      if [[ ( "${boris_common_case}" == "r0" && -z "${boris_common_previous}" ) || ( "${boris_common_case}" != "r0" && -n "${boris_common_previous}" ) ]]; then
        exec "${python_cmd}" "${script_dir}/run_managed_boris_nf_v3.py" --repo-root "${repo_root}" run --job-id "${boris_common_job}" --case "${boris_common_case}" --previous-runtime-id "${boris_common_previous}"
      fi
    fi
    boris_common_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf_v3.py\" --repo-root '([^']|'\\\\'')+' observe --runtime-id '([0-9a-f]{32})'$"
    if [[ "${recipe}" =~ ${boris_common_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_boris_nf_v3.py" --repo-root "${repo_root}" observe --runtime-id "${BASH_REMATCH[2]}"
    fi
    echo "[fullmag just] invalid managed BORIS common V3 runtime recipe" >&2
    exit 2
    ;;
  *"scripts/run_managed_boris_nf_v2.py"*)
    # Match just's quoted arguments, including escaped checkout apostrophes.
    boris_runtime_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf_v2.py\" --repo-root '([^']|'\\\\'')+' run --job-id '([0-9a-f]{32})' --resolution '(coarse|medium|fine)'$"
    if [[ "${recipe}" =~ ${boris_runtime_start_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_boris_nf_v2.py" --repo-root "${repo_root}" run --job-id "${BASH_REMATCH[2]}" --resolution "${BASH_REMATCH[3]}"
    fi
    boris_runtime_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf_v2.py\" --repo-root '([^']|'\\\\'')+' observe --runtime-id '([0-9a-f]{32})'$"
    if [[ "${recipe}" =~ ${boris_runtime_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_boris_nf_v2.py" --repo-root "${repo_root}" observe --runtime-id "${BASH_REMATCH[2]}"
    fi
    echo "[fullmag just] invalid managed BORIS V2 runtime recipe" >&2
    exit 2
    ;;
  *"scripts/run_managed_boris_nf.py"*)
    # Match just's quoted arguments, including escaped checkout apostrophes.
    boris_runtime_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf.py\" --repo-root '([^']|'\\\\'')+' start --job-id '([0-9a-f]{32})' --resolution '(coarse|medium|fine)'$"
    if [[ "${recipe}" =~ ${boris_runtime_start_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_boris_nf.py" --repo-root "${repo_root}" start --job-id "${BASH_REMATCH[2]}" --resolution "${BASH_REMATCH[3]}"
    fi
    boris_runtime_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_boris_nf.py\" --repo-root '([^']|'\\\\'')+' observe --runtime-id '([0-9a-f]{32})'$"
    if [[ "${recipe}" =~ ${boris_runtime_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_boris_nf.py" --repo-root "${repo_root}" observe --runtime-id "${BASH_REMATCH[2]}"
    fi
    echo "[fullmag just] invalid managed BORIS runtime recipe" >&2
    exit 2
    ;;
  *"scripts/verify_docker_all_runtime.py"*)
    docker_verify_pattern="^[^[:space:]]+ \"[^\"]+/scripts/verify_docker_all_runtime.py\" --repo-root \"[^\"]+\" '[^']+'$"
    if [[ ! "${recipe}" =~ ${docker_verify_pattern} ]]; then
      echo "[fullmag just] invalid all-in-Docker verification recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${resolver}" run --repo-root "${repo_root}" --profile docker-all-gpu -- "${bash_executable}" -euo pipefail -c "${recipe}"
    ;;
  *"scripts/fullmag_docker_runtime.py"*)
    docker_runtime_pattern="^[^[:space:]]+ \"[^\"]+/scripts/fullmag_docker_runtime.py\" --repo-root \"[^\"]+\" (submit-development( --source-root '[^']+')?|submit --commit '[a-f0-9]{40}'|build-image --job-id '[a-f0-9]{32}' --commit '[a-f0-9]{40}'( --development)?( --source-digest '[a-f0-9]{64}' --native-snapshot-sha256 '[a-f0-9]{64}')?( --source-root '[^']+')?|start --assembly-receipt '[^']+' --port '[0-9]{4,5}'( --frontend 'dev')?( --source-root '[^']+')?( --startup-script '[^']+')?)[[:space:]]*$"
    if [[ ! "${recipe}" =~ ${docker_runtime_pattern} ]]; then
      echo "[fullmag just] invalid all-in-Docker recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${resolver}" run --repo-root "${repo_root}" --profile docker-all-gpu -- "${bash_executable}" -euo pipefail -c "${recipe}"
    ;;
  *"scripts/verify_antenna_field_reader.py"*)
    antenna_reader_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_antenna_field_reader.py" --repo-root "[^"]+"$'
    if [[ ! "${recipe}" =~ ${antenna_reader_pattern} ]]; then
      echo "[fullmag just] invalid antenna field-reader recipe" >&2
      exit 2
    fi
    # This fixed Python-only helper owns resolver preflight, its profile lock
    # and terminal source-bound receipt. No arbitrary command is forwarded.
    exec "${python_cmd}" "${script_dir}/verify_antenna_field_reader.py" --repo-root "${repo_root}"
    ;;
  *"scripts/windows/recover_runtime.py"*)
    runtime_recovery_pattern='^[^[:space:]]+ "[^"]+/scripts/windows/recover_runtime.py" --repo-root "[^"]+" --web-port "([1-9][0-9]{0,4})"$'
    if [[ ! "${recipe}" =~ ${runtime_recovery_pattern} ]]; then
      echo "[fullmag just] invalid native runtime recovery recipe" >&2
      exit 2
    fi
    web_port="${BASH_REMATCH[1]}"
    if ! is_windows_shell || (( web_port > 65535 )); then
      echo "[fullmag just] native runtime recovery requires Windows and a port from 1 to 65535" >&2
      exit 2
    fi
    # This fixed helper owns resolver validation, both managed locks, process
    # inspection and the exact-status archive/receipt transition.
    exec "${python_cmd}" "${script_dir}/windows/recover_runtime.py" --repo-root "${repo_root}" --web-port "${web_port}"
    ;;
  *"scripts/windows/run_fullmag.ps1"*" -RunMode workspace "*)
    windows_ui_pattern='^powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "[^"]+/scripts/windows/run_fullmag.ps1" -BuildMode "(auto|true|false)" -Frontend "(static|dev)" -BackendProfile "(auto|dev|release)" -RunMode workspace -WebPort "([1-9][0-9]{0,4})"( -BuildOnly)?$'
    if [[ ! "${recipe}" =~ ${windows_ui_pattern} ]]; then
      echo "[fullmag just] invalid native Windows workspace recipe" >&2
      exit 2
    fi
    build_mode="${BASH_REMATCH[1]}"; frontend="${BASH_REMATCH[2]}"; backend_profile="${BASH_REMATCH[3]}"; web_port="${BASH_REMATCH[4]}"; build_only="${BASH_REMATCH[5]}"
    if ! is_windows_shell || (( web_port > 65535 )); then
      echo "[fullmag just] native Windows workspace requires Windows and a port from 1 to 65535" >&2
      exit 2
    fi
    if [[ -n "${build_only}" && ( "${build_mode}" == "false" || "${backend_profile}" == "auto" ) ]]; then
      echo "[fullmag just] build-only requires build=auto|true and backend_profile=dev|release" >&2
      exit 2
    fi
    # The native launcher owns storage preflight, locking and terminal receipts.
    # Dispatch only this checkout's launcher; never evaluate the recipe text.
    launcher_arguments=(-NoLogo -NoProfile -ExecutionPolicy Bypass -File "${repo_root}/scripts/windows/run_fullmag.ps1" -BuildMode "${build_mode}" -Frontend "${frontend}" -BackendProfile "${backend_profile}" -RunMode workspace -WebPort "${web_port}")
    if [[ -n "${build_only}" ]]; then launcher_arguments+=(-BuildOnly); fi
    exec powershell.exe "${launcher_arguments[@]}"
    ;;
  *"scripts/verify_control_room_sources.py"*)
    # Never execute the recipe text: accept only the fixed argument shape and
    # invoke the trusted helper from this checkout with the selected route.
    source_recipe_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_control_room_sources.py" --route (generate-client|production-source|api-hygiene|lint|openapi-import-check|typecheck-cli-check|explorer-physics-reporting-check|react-doctor|resource-client-cache-check) --repo-root "[^"]+"( --dependency-workspace "([^"]+)")?[[:space:]]*$'
    if [[ ! "${recipe}" =~ ${source_recipe_pattern} ]]; then
      echo "[fullmag just] invalid lightweight frontend recipe" >&2
      exit 2
    fi
    source_route="${BASH_REMATCH[1]}"
    dependency_workspace="${BASH_REMATCH[3]:-}"
    if [[ -n "${dependency_workspace}" ]]; then
      case "${source_route}" in
        generate-client|production-source|api-hygiene) ;;
        *) echo "[fullmag just] dependency workspace is unsupported for this source route" >&2; exit 2 ;;
      esac
      exec "${python_cmd}" -B "${script_dir}/verify_control_room_sources.py" --route "${source_route}" --repo-root "${repo_root}" --dependency-workspace "${dependency_workspace}"
    fi
    exec "${python_cmd}" -B "${script_dir}/verify_control_room_sources.py" --route "${source_route}" --repo-root "${repo_root}"
    ;;
  *"scripts/export_runner_openapi.py"*)
    export_openapi_pattern='^[^[:space:]]+ "[^"]+/scripts/export_runner_openapi.py" --repo-root "[^"]+" --job-id "([0-9a-f]{32})" --expected-commit "([0-9a-f]{40})"$'
    export_openapi_snapshot_pattern='^[^[:space:]]+ "[^"]+/scripts/export_runner_openapi.py" --repo-root "[^"]+" --job-id "([0-9a-f]{32})" --expected-commit "([0-9a-f]{40})" --source-digest "([0-9a-f]{64})" --native-snapshot-sha256 "([0-9a-f]{64})"$'
    if [[ "${recipe}" =~ ${export_openapi_snapshot_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/export_runner_openapi.py" --repo-root "${repo_root}" --job-id "${BASH_REMATCH[1]}" --expected-commit "${BASH_REMATCH[2]}" --source-digest "${BASH_REMATCH[3]}" --native-snapshot-sha256 "${BASH_REMATCH[4]}"
    fi
    if [[ ! "${recipe}" =~ ${export_openapi_pattern} ]]; then
      echo "[fullmag just] invalid managed OpenAPI export recipe" >&2
      exit 2
    fi
    # The helper owns read-only admission, path checks and its terminal proof.
    # Invoke only this checkout's helper, never the supplied recipe text.
    exec "${python_cmd}" "${script_dir}/export_runner_openapi.py" --repo-root "${repo_root}" --job-id "${BASH_REMATCH[1]}" --expected-commit "${BASH_REMATCH[2]}"
    ;;
    *"scripts/verify_development_backend_api.py"*)
    frozen_project_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --project-document-only --frozen-native-build-id "([0-9a-f]{64})" --project-document-browser$'
    if [[ "${recipe}" =~ ${frozen_project_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --project-document-only --frozen-native-build-id "${BASH_REMATCH[1]}" --project-document-browser
    fi
    frozen_project_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --project-document-only --frozen-native-build-id "([0-9a-f]{64})"( --archive-frozen-bundle)?$'
    if [[ "${recipe}" =~ ${frozen_project_pattern} ]]; then
      if ! is_windows_shell; then
        echo "[fullmag just] frozen project document verification requires Windows" >&2
        exit 2
      fi
      archive_args=()
      if [[ -n "${BASH_REMATCH[2]}" ]]; then
        archive_args=(--archive-frozen-bundle)
      fi
      exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --project-document-only --frozen-native-build-id "${BASH_REMATCH[1]}" "${archive_args[@]}"
    fi
    compute_cancellation_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --compute-cancellation-only --frozen-native-build-id "([0-9a-f]{64})"$'
    if [[ "${recipe}" =~ ${compute_cancellation_pattern} ]]; then
      if ! is_windows_shell; then
        echo "[fullmag just] compute cancellation API verification requires Windows" >&2
        exit 2
      fi
      exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --compute-cancellation-only --frozen-native-build-id "${BASH_REMATCH[1]}"
    fi
    compute_host_initialization_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --compute-host-initialization-only --frozen-native-build-id "([0-9a-f]{64})"$'
    compute_scheduler_cancellation_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --compute-scheduler-cancellation-only --frozen-native-build-id "([0-9a-f]{64})"$'
    if [[ "${recipe}" =~ ${compute_scheduler_cancellation_pattern} ]]; then
      if ! is_windows_shell; then
        echo "[fullmag just] compute scheduler cancellation verification requires Windows" >&2
        exit 2
      fi
      exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --compute-scheduler-cancellation-only --frozen-native-build-id "${BASH_REMATCH[1]}"
    fi
    if [[ "${recipe}" =~ ${compute_host_initialization_pattern} ]]; then
      if ! is_windows_shell; then
        echo "[fullmag just] compute host initialization verification requires Windows" >&2
        exit 2
      fi
      exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --compute-host-initialization-only --frozen-native-build-id "${BASH_REMATCH[1]}"
    fi
      candidate_preparation_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --candidate-preparation-only$'
      if [[ "${recipe}" =~ ${candidate_preparation_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --candidate-preparation-only
      fi
      consumer_pump_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --consumer-pump-owner-bundle "([0-9a-f]{32})"$'
      active_run_paused_refusal_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --active-run-refusal-owner-bundle "([0-9a-f]{32})" --active-run-scenario "paused"$'
      if [[ "${recipe}" =~ ${active_run_paused_refusal_pattern} ]]; then
        if ! is_windows_shell; then
          echo "[fullmag just] active-run restart verification requires Windows" >&2
          exit 2
        fi
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --active-run-refusal-owner-bundle "${BASH_REMATCH[1]}" --active-run-scenario paused
      fi
      active_run_refusal_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --active-run-refusal-owner-bundle "([0-9a-f]{32})"$'
      if [[ "${recipe}" =~ ${active_run_refusal_pattern} ]]; then
        if ! is_windows_shell; then
          echo "[fullmag just] active-run restart verification requires Windows" >&2
          exit 2
        fi
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --active-run-refusal-owner-bundle "${BASH_REMATCH[1]}"
      fi
      start_freeze_race_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --start-freeze-race-only$'
      if [[ "${recipe}" =~ ${start_freeze_race_pattern} ]]; then
        if ! is_windows_shell; then
          echo "[fullmag just] Start/freeze race verification requires Windows" >&2
          exit 2
        fi
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --start-freeze-race-only
      fi
      if [[ "${recipe}" =~ ${consumer_pump_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --consumer-pump-owner-bundle "${BASH_REMATCH[1]}"
      fi
      consumer_readiness_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --consumer-readiness-only$'
      if [[ "${recipe}" =~ ${consumer_readiness_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --consumer-readiness-only
      fi
      restart_consumer_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --restart-consumer-only$'
      if [[ "${recipe}" =~ ${restart_consumer_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --restart-consumer-only
      fi
      observer_pause_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --observer-pause-only$'
      if [[ "${recipe}" =~ ${observer_pause_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --observer-pause-only
      fi
      project_document_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_backend_api.py" --repo-root "[^"]+" --project-document-only$'
      if [[ "${recipe}" =~ ${project_document_pattern} ]]; then
        exec "${python_cmd}" "${script_dir}/verify_development_backend_api.py" --repo-root "${repo_root}" --project-document-only
      fi
      echo "[fullmag just] unsupported development API check recipe" >&2
      exit 2
      ;;
    *"scripts/verify_development_handoff.py"*)
    handoff_check_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_development_handoff.py" --repo-root "[^"]+"$'
    if [[ ! "${recipe}" =~ ${handoff_check_pattern} ]]; then
      echo "[fullmag just] invalid development handoff check recipe" >&2
      exit 2
    fi
    # This fixed interpreted route owns preflight, its worktree lease and
    # terminal evidence; it does not prepare or migrate compatibility links.
    exec "${python_cmd}" "${script_dir}/verify_development_handoff.py" --repo-root "${repo_root}"
    ;;
esac

# Read-only listing/help recipes must not create a storage marker or any
# compatibility path.  The resolver's own read-only actions can therefore be
# used for inspection even when the checkout has not been initialized yet.
if [[ "${recipe}" == *"fullmag_storage.py"* &&
      "${recipe}" != *"--create"* &&
      "${recipe}" != *"prepare-links"* &&
      "${recipe}" != *" run "* &&
      "${recipe}" != *" register "* &&
      "${recipe}" != *" finish "* ]]; then
  FULLMAG_STORAGE_PYTHON="${python_cmd}" exec "${bash_executable}" -euo pipefail -c "${recipe}"
fi
case "${recipe}" in
  *"just --list"*|*"just --list --"*) exec "${bash_executable}" -euo pipefail -c "${recipe}" ;;
esac

# Read-only capability matrix validation has no mutable project path. Keep it
# outside compatibility-link preparation, just like the fixed Rust routes.
case "${recipe}" in
  *"scripts/validate_mixed_p1_capability_contract.py"*|*"scripts.test_validate_mixed_p1_capability_contract"*)
    exec bash -euo pipefail -c "${recipe}"
    ;;
esac

# Fixed offline BORIS provisioning owns resolver admission and its context lock.
case "${recipe}" in
  *"scripts/local_runner/boris_toolchain.py"*)
    boris_context_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/boris_toolchain.py\" prepare-image-context --repo-root '([^']+)' --bundle '([^']+)' --wheel-bundle '([^']+)' --base-image '(sha256:[a-f0-9]{64})'$"
    if [[ "${recipe}" =~ ${boris_context_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/boris_toolchain.py" prepare-image-context --repo-root "${repo_root}" --bundle "${BASH_REMATCH[2]}" --wheel-bundle "${BASH_REMATCH[3]}" --base-image "${BASH_REMATCH[4]}"
    fi
    boris_image_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/boris_toolchain.py\" build-image --repo-root '([^']+)' --context '([^']+)' --tag '(fullmag/boris-toolchain:[a-z0-9][a-z0-9_.-]{0,100})'$"
    if [[ "${recipe}" =~ ${boris_image_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/boris_toolchain.py" build-image --repo-root "${repo_root}" --context "${BASH_REMATCH[2]}" --tag "${BASH_REMATCH[3]}"
    fi
    echo "[fullmag just] invalid BORIS provisioning recipe" >&2
    exit 2
    ;;
esac

# Fixed BORIS source capture/provisioning admits immutable toolchain proof.
case "${recipe}" in
  *"scripts/local_runner/boris_cpu.py"*)
    boris_source_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/boris_cpu.py\" prepare-image-context --repo-root '([^']+)' --boris-source '([^']+)' --toolchain-image '(sha256:[a-f0-9]{64})' --toolchain-proof '([^']+)' --toolchain-context '([^']+)' --toolchain-container '([a-f0-9]{64})'$"
    if [[ "${recipe}" =~ ${boris_source_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/boris_cpu.py" prepare-image-context --repo-root "${repo_root}" --boris-source "${BASH_REMATCH[2]}" --toolchain-image "${BASH_REMATCH[3]}" --toolchain-proof "${BASH_REMATCH[4]}" --toolchain-context "${BASH_REMATCH[5]}" --toolchain-container "${BASH_REMATCH[6]}"
    fi
    boris_source_image_pattern="^[^[:space:]]+ \"[^\"]+/scripts/local_runner/boris_cpu.py\" build-image --repo-root '([^']+)' --context '([^']+)' --tag '(fullmag/boris-cpu:[a-z0-9][a-z0-9_.-]{0,100})'$"
    if [[ "${recipe}" =~ ${boris_source_image_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/local_runner/boris_cpu.py" build-image --repo-root "${repo_root}" --context "${BASH_REMATCH[2]}" --tag "${BASH_REMATCH[3]}"
    fi
    echo "[fullmag just] invalid BORIS source provisioning recipe" >&2
    exit 2
    ;;
esac

# Runner actions own their storage preflight and per-job/per-worktree locks.
# Holding the generic worktree lock while `wait` polls would prevent the
# coordinator from executing that same worktree's queued job.
case "${recipe}" in
  *"test_local_runner_"*|*"scripts/tests/local_runner"*|*"test_storage_capabilities.py"*)
    "${python_cmd}" "${resolver}" resolve --repo-root "${repo_root}" >/dev/null
    export PYTHONDONTWRITEBYTECODE=1
    exec bash -euo pipefail -c "${recipe}"
    ;;
  *"scripts/local_runner/Dockerfile.coordinator"*|*"scripts/local_runner/Dockerfile.build"*)
    "${python_cmd}" "${resolver}" resolve --repo-root "${repo_root}" >/dev/null
    exec bash -euo pipefail -c "${recipe}"
    ;;
  *"scripts/local_runner_cli.py"*)
    FULLMAG_STORAGE_PYTHON="${python_cmd}" exec bash -euo pipefail -c "${recipe}"
    ;;
  *"scripts/diagnose_managed_fem_startup.py"*)
    "${python_cmd}" "${resolver}" resolve --repo-root "${repo_root}" >/dev/null
    export PYTHONDONTWRITEBYTECODE=1
    exec bash -euo pipefail -c "${recipe}"
    ;;
  *"scripts/run_comsol_dispersion_benchmark.py"*|*"scripts/run_de_100nm_pilot.py"*)
    # The benchmark consumes an already completed runner build.  Its Python
    # entry point acquires the per-worktree build lock around the immutable
    # receipt check and Compose run, so it must not enter the generic heavy
    # lock that rejects all commands while the container coordinator is
    # enrolled on Windows.
    "${python_cmd}" "${resolver}" resolve --repo-root "${repo_root}" >/dev/null
    export PYTHONDONTWRITEBYTECODE=1
    exec bash -euo pipefail -c "${recipe}"
    ;;
esac

# These plain-Rust package routes have fixed commands and own their resolver
# paths/lock inside the dedicated helper. Do not run the generic compatibility-
# link or heavy-build wrapper for them.
case "${recipe}" in
  *"scripts/run_managed_transport_oracles.py"*)
    transport_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_transport_oracles.py\" --repo-root \"[^\"]+\" start --job-id '([0-9a-f]{32})' --commit '([0-9a-f]{40})' --source-digest '([0-9a-f]{64})' --native-snapshot-sha256 '([0-9a-f]{64})'$"
    if [[ "${recipe}" =~ ${transport_start_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_transport_oracles.py" --repo-root "${repo_root}" start --job-id "${BASH_REMATCH[1]}" --commit "${BASH_REMATCH[2]}" --source-digest "${BASH_REMATCH[3]}" --native-snapshot-sha256 "${BASH_REMATCH[4]}"
    fi
    transport_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_transport_oracles.py\" --repo-root \"[^\"]+\" observe --run-root '([^']+)'$"
    if [[ "${recipe}" =~ ${transport_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_transport_oracles.py" --repo-root "${repo_root}" observe --run-root "${BASH_REMATCH[1]}"
    fi
    echo "[fullmag just] invalid managed transport oracle recipe" >&2
    exit 2
    ;;
  *"scripts/run_managed_antenna_http_ram.py"*)
    antenna_http_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_antenna_http_ram.py\" --repo-root \"[^\"]+\" start --job-id '([0-9a-f]{32})' --commit '([0-9a-f]{40})' --source-digest '([0-9a-f]{64})' --native-snapshot-sha256 '([0-9a-f]{64})'( --fixture '(magnetic|nonmagnetic|closedloop)')?( --verify-cold-import)?( --standalone)?( --browser-inspection-port '([0-9]{4,5})')?$"
    if [[ "${recipe}" =~ ${antenna_http_start_pattern} ]]; then
      antenna_http_args=()
      if [[ -n "${BASH_REMATCH[6]}" ]]; then antenna_http_args+=(--fixture "${BASH_REMATCH[6]}"); fi
      if [[ -n "${BASH_REMATCH[7]}" ]]; then antenna_http_args+=(--verify-cold-import); fi
      if [[ -n "${BASH_REMATCH[8]}" ]]; then antenna_http_args+=(--standalone); fi
      if [[ -n "${BASH_REMATCH[10]}" ]]; then antenna_http_args+=(--browser-inspection-port "${BASH_REMATCH[10]}"); fi
      exec "${python_cmd}" "${script_dir}/run_managed_antenna_http_ram.py" --repo-root "${repo_root}" start --job-id "${BASH_REMATCH[1]}" --commit "${BASH_REMATCH[2]}" --source-digest "${BASH_REMATCH[3]}" --native-snapshot-sha256 "${BASH_REMATCH[4]}" "${antenna_http_args[@]}"
    fi
    antenna_http_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_antenna_http_ram.py\" --repo-root \"[^\"]+\" observe --run-root '([^']+)'$"
    if [[ "${recipe}" =~ ${antenna_http_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_antenna_http_ram.py" --repo-root "${repo_root}" observe --run-root "${BASH_REMATCH[1]}"
    fi
    antenna_http_complete_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_antenna_http_ram.py\" --repo-root \"[^\"]+\" complete-browser --run-root '([^']+)' --proof-sha256 '([0-9a-f]{64})'$"
    if [[ "${recipe}" =~ ${antenna_http_complete_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_antenna_http_ram.py" --repo-root "${repo_root}" complete-browser --run-root "${BASH_REMATCH[1]}" --proof-sha256 "${BASH_REMATCH[2]}"
    fi
    echo "[fullmag just] invalid managed antenna HTTP RAM recipe" >&2
    exit 2
    ;;
  *"scripts/run_managed_antenna_ram.py"*)
    antenna_ram_start_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_antenna_ram.py\" --repo-root \"[^\"]+\" start --job-id '([0-9a-f]{32})' --commit '([0-9a-f]{40})' --source-digest '([0-9a-f]{64})' --native-snapshot-sha256 '([0-9a-f]{64})'( --standalone)?$"
    if [[ "${recipe}" =~ ${antenna_ram_start_pattern} ]]; then
      standalone_args=()
      if [[ -n "${BASH_REMATCH[5]}" ]]; then standalone_args=(--standalone); fi
      exec "${python_cmd}" "${script_dir}/run_managed_antenna_ram.py" --repo-root "${repo_root}" start --job-id "${BASH_REMATCH[1]}" --commit "${BASH_REMATCH[2]}" --source-digest "${BASH_REMATCH[3]}" --native-snapshot-sha256 "${BASH_REMATCH[4]}" "${standalone_args[@]}"
    fi
    antenna_ram_observe_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_antenna_ram.py\" --repo-root \"[^\"]+\" observe --run-root '([^']+)'$"
    if [[ "${recipe}" =~ ${antenna_ram_observe_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/run_managed_antenna_ram.py" --repo-root "${repo_root}" observe --run-root "${BASH_REMATCH[1]}"
    fi
    echo "[fullmag just] invalid managed antenna RAM recipe" >&2
    exit 2
    ;;
  *"scripts/run_managed_browser.py"*)
    managed_browser_snapshot_pattern="^[^[:space:]]+ \"[^\"]+/scripts/run_managed_browser.py\" --repo-root \"[^\"]+\" --job-id '([0-9a-f]{32})' --commit '([0-9a-f]{40})' --source-digest '([0-9a-f]{64})' --native-snapshot-sha256 '([0-9a-f]{64})' --port '([0-9]{4,5})'( --ephemeral)?$"
    if [[ "${recipe}" =~ ${managed_browser_snapshot_pattern} ]]; then
      managed_browser_args=(--repo-root "${repo_root}" --job-id "${BASH_REMATCH[1]}" --commit "${BASH_REMATCH[2]}" --source-digest "${BASH_REMATCH[3]}" --native-snapshot-sha256 "${BASH_REMATCH[4]}" --port "${BASH_REMATCH[5]}")
      if [[ -n "${BASH_REMATCH[6]}" ]]; then
        managed_browser_args+=(--ephemeral)
      fi
      exec "${python_cmd}" "${script_dir}/run_managed_browser.py" "${managed_browser_args[@]}"
    fi
    managed_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/run_managed_browser.py" --repo-root "[^"]+" --job-id ([0-9a-f]{32}) --commit ([0-9a-f]{40}) --port ([0-9]{4,5})$'
    if [[ ! "${recipe}" =~ ${managed_browser_pattern} ]]; then
      echo "[fullmag just] invalid managed browser recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/run_managed_browser.py" --repo-root "${repo_root}" --job-id "${BASH_REMATCH[1]}" --commit "${BASH_REMATCH[2]}" --port "${BASH_REMATCH[3]}"
    ;;
  *"scripts/verify_saved_fem_archive_roundtrip.py"*)
    roundtrip_recipe_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_saved_fem_archive_roundtrip.py" --repo-root "[^"]+"$'
    if [[ ! "${recipe}" =~ ${roundtrip_recipe_pattern} ]]; then
      echo "[fullmag just] invalid saved FEM archive recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/verify_saved_fem_archive_roundtrip.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_pinned_dataset_browser.py"*)
    preparation_workspace_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3268 --scenario preparation-workspace$'
    if [[ "${recipe}" =~ ${preparation_workspace_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3268 --scenario preparation-workspace
    fi
    antenna_workspace_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3274 --scenario antenna-workspace-authoring( --dependency-workspace "([^"]+)")?[[:space:]]*$'
    if [[ "${recipe}" =~ ${antenna_workspace_browser_pattern} ]]; then
      dependency_workspace="${BASH_REMATCH[2]}"
      if [[ -n "${dependency_workspace}" ]]; then
        exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3274 --scenario antenna-workspace-authoring --dependency-workspace "${dependency_workspace}"
      fi
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3274 --scenario antenna-workspace-authoring
    fi
    antenna_spectrum_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3265 --scenario antenna-source-spectrum( --dependency-workspace "([^"]+)")?[[:space:]]*$'
    if [[ "${recipe}" =~ ${antenna_spectrum_browser_pattern} ]]; then
      dependency_workspace="${BASH_REMATCH[2]:-}"
      if [[ -n "${dependency_workspace}" ]]; then
        exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3265 --scenario antenna-source-spectrum --dependency-workspace "${dependency_workspace}"
      fi
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3265 --scenario antenna-source-spectrum
    fi
    artifact_field_overlay_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3276 --scenario artifact-field-overlay$'
    if [[ "${recipe}" =~ ${artifact_field_overlay_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3276 --scenario artifact-field-overlay
    fi
    antenna_visualization_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3262 --scenario antenna-visualization$'
    if [[ "${recipe}" =~ ${antenna_visualization_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3262 --scenario antenna-visualization
    fi
    inspector_routing_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3261 --scenario inspector-routing$'
    if [[ "${recipe}" =~ ${inspector_routing_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3261 --scenario inspector-routing
    fi
    cpw_viewport_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3260 --scenario antenna-cpw-viewport$'
    if [[ "${recipe}" =~ ${cpw_viewport_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3260 --scenario antenna-cpw-viewport
    fi
    transport_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3254 --scenario antenna-transport-drafts$'
    if [[ "${recipe}" =~ ${transport_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3254 --scenario antenna-transport-drafts
    fi
    port_diagnostics_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3263 --scenario antenna-port-diagnostics$'
    if [[ "${recipe}" =~ ${port_diagnostics_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3263 --scenario antenna-port-diagnostics
    fi
    solve_targets_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3256 --scenario antenna-solve-targets$'
    if [[ "${recipe}" =~ ${solve_targets_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3256 --scenario antenna-solve-targets
    fi
    port_editor_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3264 --scenario antenna-port-editor( --dependency-workspace "([^"]+)")?[[:space:]]*$'
    if [[ "${recipe}" =~ ${port_editor_browser_pattern} ]]; then
      dependency_workspace="${BASH_REMATCH[2]:-}"
      if [[ -n "${dependency_workspace}" ]]; then
        exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3264 --scenario antenna-port-editor --dependency-workspace "${dependency_workspace}"
      fi
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3264 --scenario antenna-port-editor
    fi
    inspector_actions_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3257 --scenario inspector-actions$'
    if [[ "${recipe}" =~ ${inspector_actions_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3257 --scenario inspector-actions
    fi
    primitive_color_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3257 --scenario primitive-color-inspector$'
    if [[ "${recipe}" =~ ${primitive_color_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3257 --scenario primitive-color-inspector
    fi
    stations_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3253 --scenario antenna-microstrip-stations( --dependency-workspace "([^"]+)")?[[:space:]]*$'
    object_material_editor_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3266 --scenario object-material-editor$'
    if [[ "${recipe}" =~ ${object_material_editor_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3266 --scenario object-material-editor
    fi
    regional_drive_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3272 --scenario antenna-regional-drive$'
    if [[ "${recipe}" =~ ${regional_drive_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3272 --scenario antenna-regional-drive
    fi
    drive_editor_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3265 --scenario antenna-drive-editor$'
    if [[ "${recipe}" =~ ${drive_editor_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3265 --scenario antenna-drive-editor
    fi
    if [[ "${recipe}" =~ ${stations_browser_pattern} ]]; then
      dependency_workspace="${BASH_REMATCH[2]:-}"
      if [[ -n "${dependency_workspace}" ]]; then
        exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3253 --scenario antenna-microstrip-stations --dependency-workspace "${dependency_workspace}"
      fi
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3253 --scenario antenna-microstrip-stations
    fi
    antenna_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3252 --scenario antenna-external-lead-inspection$'
    if [[ "${recipe}" =~ ${antenna_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3252 --scenario antenna-external-lead-inspection
    fi
    study_profile_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3256 --scenario study-execution-profile$'
    if [[ "${recipe}" =~ ${study_profile_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3256 --scenario study-execution-profile
    fi
    explorer_physics_browser_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+" --port 3259 --scenario explorer-physics-reporting$'
    if [[ "${recipe}" =~ ${explorer_physics_browser_pattern} ]]; then
      exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}" --port 3259 --scenario explorer-physics-reporting
    fi
    browser_recipe_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_pinned_dataset_browser.py" --repo-root "[^"]+"$'
    if [[ ! "${recipe}" =~ ${browser_recipe_pattern} ]]; then
      echo "[fullmag just] invalid pinned dataset browser recipe" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/verify_pinned_dataset_browser.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_project_entrypoint_runtime.py"*)
    exec "${python_cmd}" "${script_dir}/verify_project_entrypoint_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_project_python_runtime.py"*)
    exec "${python_cmd}" "${script_dir}/verify_project_python_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_project_api_runtime.py"*)
    if [[ "${recipe}" == *"--include-project-run"* ]]; then
      exec "${python_cmd}" "${script_dir}/verify_project_api_runtime.py" --include-project-run --repo-root "${repo_root}"
    fi
    if [[ "${recipe}" == *"--include-websocket"* ]]; then
      exec "${python_cmd}" "${script_dir}/verify_project_api_runtime.py" --include-websocket --repo-root "${repo_root}"
    fi
    exec "${python_cmd}" "${script_dir}/verify_project_api_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_resource_discovery_runtime.py"*)
    exec "${python_cmd}" "${script_dir}/verify_resource_discovery_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_accepted_fdm_gpu_runtime.py"*)
    exec "${python_cmd}" "${script_dir}/verify_accepted_fdm_gpu_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_project_active_run_runtime.py"*)
    frozen_active_pattern='^[^[:space:]]+ "[^"]+/scripts/verify_project_active_run_runtime.py" --repo-root "[^"]+" --frozen-native-build-id "([0-9a-f]{64})"$'
    if [[ "${recipe}" =~ ${frozen_active_pattern} ]]; then
      if ! is_windows_shell; then
        echo "[fullmag just] frozen active-run verification requires Windows" >&2
        exit 2
      fi
      exec "${python_cmd}" "${script_dir}/verify_project_active_run_runtime.py" --repo-root "${repo_root}" --frozen-native-build-id "${BASH_REMATCH[1]}"
    fi
    if [[ "${recipe}" == *"--frozen-native-build-id"* ]]; then
      echo "[fullmag just] frozen active-run verification requires a lowercase SHA-256 build ID" >&2
      exit 2
    fi
    exec "${python_cmd}" "${script_dir}/verify_project_active_run_runtime.py" --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route project-application-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route project-application-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route project-application-test"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route project-application-test --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route project-entrypoint-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route project-entrypoint-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route cli-source-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route cli-source-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-source-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-source-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-service-source-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-service-source-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-resource-pool-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-resource-pool-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-resource-pool-discovery-smoke"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-resource-pool-discovery-smoke --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route runtime-control-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route runtime-control-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-worker-check"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-worker-check --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-cancel-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-cancel-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-prestart-cancel-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-prestart-cancel-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-automatic-retry-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-automatic-retry-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-retry-recovery-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-retry-recovery-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-supervisor-process-exit-recovery-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-supervisor-process-exit-recovery-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-pool-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-pool-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-discovery-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-discovery-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-persistent-cursor-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-persistent-cursor-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-parallel-resources-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-parallel-resources-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-resource-pool-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-resource-pool-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-dynamic-resource-pool-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-dynamic-resource-pool-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-resident-discovery-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-resident-discovery-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-resident-drain-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-resident-drain-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-accepted-scheduler-retry-e2e"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-accepted-scheduler-retry-e2e --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-preparation-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-preparation-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-project-run-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-project-run-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-recovery-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-recovery-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-scene-resource-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-scene-resource-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route authoring-contract-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route authoring-contract-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route authoring-scene-adapter-tests"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route authoring-scene-adapter-tests --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route api-openapi-codegen"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route api-openapi-codegen --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route fem-capability-contract"*)
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --route fem-capability-contract --repo-root "${repo_root}"
    ;;
  *"scripts/verify_session_persistence.py"*"--route"*)
    echo "Unsupported explicit verification route; refusing default session tests" >&2
    exit 2
    ;;
  *"scripts/verify_session_persistence.py"*"--repo-root"*)
    if [[ "${recipe}" == *"prepare-links"* || "${recipe}" == *"fullmag_storage.py"* || "${recipe}" == *"cargo test"* ]]; then
      echo "[fullmag just] invalid session persistence recipe body" >&2
      exit 2
    fi
    # Do not evaluate the recipe text here: a composite recipe must never be
    # able to smuggle a second command around the generic storage guard.
    exec "${python_cmd}" "${script_dir}/verify_session_persistence.py" --repo-root "${repo_root}"
    ;;
esac

# The Windows PowerShell launchers select their own storage profile and hold
# the core lock through the managed entrypoint.  Letting the generic Linux /
# Windows-native preflight create links first would select the wrong profile.
if is_windows_shell; then
  case "${recipe}" in
    *"scripts/windows/run_fullmag.ps1"*|*"scripts/windows/run_fullmag_fem.ps1"*|*"scripts/windows/run_fullmag_wsl.ps1"*|*"scripts/windows/setup_fullmag.ps1"*|*"scripts/windows/verify_fem_frequency_domain_native_contract.ps1"*|*"scripts/windows/build_windows_msi.ps1"*)
      exec "${bash_executable}" -euo pipefail -c "${recipe}"
      ;;
  esac
fi

# These legacy bodies would write outside the resolver's approved roots.  Stop
# before prepare-links or any child process can mutate the checkout.  Recipes
# can be migrated by replacing the literal with the exported resolver value.
case "${recipe}" in
  *"/tmp/fullmag-"*|*"/tmp/fullmag/"*|*"native/build"*)
    echo "[fullmag just] unsupported legacy storage path in recipe; use resolver-provided build/cache paths" >&2
    exit 2
    ;;
esac

# Compatibility links are only created after all destinations and existing
# source paths have been validated by the resolver.  Existing real paths are
# intentionally rejected so a legacy build cannot be overwritten implicitly.
# Frontend recipes also need the managed node_modules/Next/output links; keep
# this detection in step with the Make shell boundary because `just` recipes
# do not share an exported environment with a separate prerequisite.
prepare_args=(--compat)
case "${recipe}" in
  *"apps/control-room"*|*"WEB_APP_DIR"*|*"pnpm"*) prepare_args+=(--frontend) ;;
esac
"${python_cmd}" "${resolver}" prepare-links --repo-root "${repo_root}" "${prepare_args[@]}" >/dev/null

# Run the complete recipe body through the core runner.  This is the lock
# boundary: the runner resolves the same environment and holds the per-
# worktree OS lock until every nested bash/docker/cargo command has finished.
# Its owner token is inherited by nested `just` calls, which are reentrant.
# Git Bash otherwise rewrites POSIX-looking bind targets before Docker Desktop
# sees them.  Install a shell-local wrapper so only Docker invocations disable
# that conversion; resolver/Python commands still receive normal Windows paths.
run_recipe="${recipe}"
if is_windows_shell && [[ "${recipe}" == *"docker compose"* ]]; then
  run_recipe='docker() { MSYS_NO_PATHCONV=1 command docker "$@"; }; '"${recipe}"
fi
exec "${python_cmd}" "${resolver}" run --repo-root "${repo_root}" -- \
  "${bash_executable}" -euo pipefail -c "${run_recipe}"
