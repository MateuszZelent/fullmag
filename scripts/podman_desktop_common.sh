#!/usr/bin/env bash
# Shared Podman helpers for Linux Tauri desktop builds, tests, and GUI diagnostics.
# Designed to operate with zero dependency on the `docker` CLI, keeping the source
# checkout strictly read-only and Cargo build outputs outside `<repo>/target`.

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  echo "This script is a library meant to be sourced, not executed directly." >&2
  exit 2
fi

PODMAN_DESKTOP_DEFAULT_BUILDER_IMAGE="localhost/fullmag-linux-desktop-build:ubuntu24.04"
PODMAN_DESKTOP_DEFAULT_GUI_IMAGE="localhost/fullmag-linux-desktop-gui-diag:ubuntu24.04"

# Named Podman volumes dedicated to Linux desktop builds. Deliberately distinct
# from `fullmag-shared-*` and `fullmag-worktree-*` DEV volumes to avoid collisions
# with Docker DEV group lifecycle and worktree garbage collection.
PODMAN_DESKTOP_CARGO_VOLUME="${FULLMAG_PODMAN_DESKTOP_CARGO_VOLUME:-fullmag-podman-desktop-cargo-v1}"
PODMAN_DESKTOP_TARGET_VOLUME="${FULLMAG_PODMAN_DESKTOP_TARGET_VOLUME:-fullmag-podman-desktop-target-v1}"
PODMAN_DESKTOP_PNPM_VOLUME="${FULLMAG_PODMAN_DESKTOP_PNPM_VOLUME:-fullmag-podman-desktop-pnpm-v1}"

PODMAN_DESKTOP_CONTAINER_CARGO_HOME="/opt/fullmag-podman/cargo-home"
PODMAN_DESKTOP_CONTAINER_TARGET_DIR="/opt/fullmag-podman/cargo-target"
PODMAN_DESKTOP_CONTAINER_PNPM_STORE="/opt/fullmag-podman/pnpm-store"

PODMAN_BIN=""
PODMAN_ENGINE_MODE=""
PODMAN_ENGINE_URL=""
PODMAN_CMD=()
PODMAN_DESKTOP_ACTIVE_CTX_DIR=""

podman_desktop_cleanup_ctx() {
  if [[ -n "${PODMAN_DESKTOP_ACTIVE_CTX_DIR:-}" && -d "${PODMAN_DESKTOP_ACTIVE_CTX_DIR}" ]]; then
    rm -rf "${PODMAN_DESKTOP_ACTIVE_CTX_DIR}"
  fi
  PODMAN_DESKTOP_ACTIVE_CTX_DIR=""
}

podman_desktop_log() {
  printf '[fullmag-podman-desktop] %s\n' "$*"
}

podman_desktop_die() {
  printf '[fullmag-podman-desktop] ERROR: %s\n' "$*" >&2
  exit 1
}

podman_desktop_format_cmd() {
  local out=""
  local arg
  for arg in "$@"; do
    if [[ -n "$out" ]]; then
      out+=" "
    fi
    out+="$(printf '%q' "$arg")"
  done
  printf '%s' "$out"
}

podman_desktop_canonical_existing_dir() {
  local target="$1"
  [[ -d "$target" ]] || podman_desktop_die "Directory does not exist: ${target}"
  (cd "$target" && pwd -P)
}

podman_desktop_lexical_abspath() {
  local raw="$1"
  [[ -n "$raw" ]] || podman_desktop_die "Path cannot be empty."
  if [[ "$raw" != /* ]]; then
    raw="$(pwd -P)/${raw}"
  fi
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os, sys; print(os.path.normpath(os.path.abspath(sys.argv[1])))' "$raw"
    return
  fi
  # Pure-bash lexical normalization (resolves `.` and `..` without following symlinks).
  local IFS='/'
  local -a parts=()
  local -a stack=()
  read -r -a parts <<< "$raw"
  local part
  for part in "${parts[@]}"; do
    case "$part" in
      ""|".") continue ;;
      "..")
        if [[ ${#stack[@]} -gt 0 ]]; then
          unset 'stack[${#stack[@]}-1]'
        fi
        ;;
      *) stack+=("$part") ;;
    esac
  done
  if [[ ${#stack[@]} -eq 0 ]]; then
    printf '/\n'
  else
    local joined=""
    for part in "${stack[@]}"; do
      joined+="/${part}"
    done
    printf '%s\n' "$joined"
  fi
}

podman_desktop_real_abspath() {
  local raw="$1"
  [[ -n "$raw" ]] || podman_desktop_die "Path cannot be empty."
  local lexical
  lexical="$(podman_desktop_lexical_abspath "$raw")"
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$lexical"
    return
  fi
  local dir_part="$lexical"
  local -a tail_parts=()
  while [[ ! -d "$dir_part" && "$dir_part" != "/" ]]; do
    tail_parts=("$(basename "$dir_part")" "${tail_parts[@]}")
    dir_part="$(dirname "$dir_part")"
  done
  local resolved
  resolved="$(cd "$dir_part" && pwd -P)"
  local part
  for part in "${tail_parts[@]}"; do
    if [[ "$resolved" == "/" ]]; then
      resolved="/${part}"
    else
      resolved="${resolved}/${part}"
    fi
  done
  printf '%s\n' "$resolved"
}

podman_desktop_is_inside_dir() {
  local candidate="$1"
  local base="$2"
  [[ "$candidate" == "$base" || "$candidate" == "${base}/"* ]]
}

podman_desktop_resolve_source_root() {
  local requested="${1:-}"
  local fallback_root="$2"
  local root
  if [[ -n "$requested" ]]; then
    root="$(podman_desktop_canonical_existing_dir "$requested")"
  else
    root="$(podman_desktop_canonical_existing_dir "$fallback_root")"
  fi
  [[ -f "${root}/Cargo.toml" ]] || podman_desktop_die "Source root is missing Cargo.toml: ${root}"
  [[ -f "${root}/apps/desktop/src-tauri/Cargo.toml" ]] || podman_desktop_die "Source root is missing apps/desktop/src-tauri/Cargo.toml: ${root}"
  [[ -f "${root}/docker/linux-desktop/Dockerfile" ]] || podman_desktop_die "Source root is missing docker/linux-desktop/Dockerfile: ${root}"
  printf '%s\n' "$root"
}

podman_desktop_find_main_checkout() {
  local source_root="$1"
  if command -v git >/dev/null 2>&1; then
    local main_line
    main_line="$(git -C "$source_root" worktree list --porcelain 2>/dev/null | awk '/^worktree / { sub(/^worktree /, ""); print; exit }' || true)"
    if [[ -n "$main_line" && -d "$main_line" ]]; then
      (cd "$main_line" && pwd -P)
      return
    fi
  fi
  printf '%s\n' "$source_root"
}

# Safely read a single key from a .env file without sourcing or executing code.
podman_desktop_read_env_key() {
  local env_file="$1"
  local key="$2"
  [[ -f "$env_file" ]] || return 0
  local line=""
  local value=""
  while IFS= read -r line || [[ -n "$line" ]]; do
    line="${line%$'\r'}"
    # Skip leading whitespace and comments.
    line="${line#"${line%%[![:space:]]*}"}"
    [[ -z "$line" || "$line" == \#* ]] && continue
    if [[ "$line" == "${key}="* ]]; then
      value="${line#*=}"
      # Trim surrounding whitespace.
      value="${value#"${value%%[![:space:]]*}"}"
      value="${value%"${value##*[![:space:]]}"}"
      # Strip matching single or double quotes.
      if [[ ${#value} -ge 2 ]]; then
        if [[ "${value:0:1}" == "'" && "${value: -1}" == "'" ]]; then
          value="${value:1:${#value}-2}"
        elif [[ "${value:0:1}" == '"' && "${value: -1}" == '"' ]]; then
          value="${value:1:${#value}-2}"
        fi
      fi
    fi
  done < "$env_file"
  printf '%s' "$value"
}

podman_desktop_worktree_slug() {
  local source_root="$1"
  local base
  base="$(basename "$source_root" | tr '[:upper:]' '[:lower:]' | sed -E 's/[^a-z0-9._-]+/-/g; s/^-+//; s/-+$//')"
  [[ -n "$base" ]] || base="fullmag"
  local hash="00000000"
  if command -v sha256sum >/dev/null 2>&1; then
    hash="$(printf '%s' "$source_root" | sha256sum | cut -c1-8)"
  elif command -v python3 >/dev/null 2>&1; then
    hash="$(python3 -c 'import hashlib, sys; print(hashlib.sha256(sys.argv[1].encode()).hexdigest()[:8])' "$source_root")"
  fi
  printf '%s-%s\n' "$base" "$hash"
}

podman_desktop_resolve_output_dir() {
  local requested="${1:-}"
  local source_root="$2"
  local subdir="${3:-}"
  local dry_run="${4:-0}"
  local raw_out=""

  if [[ -n "$requested" ]]; then
    raw_out="$requested"
  else
    local slug
    slug="$(podman_desktop_worktree_slug "$source_root")"
    raw_out="${XDG_CACHE_HOME:-${HOME}/.cache}/fullmag/desktop-podman/${slug}"
    if [[ -n "$subdir" ]]; then
      raw_out="${raw_out}/${subdir}"
    fi
  fi

  local lexical_out real_out lexical_source real_source
  lexical_out="$(podman_desktop_lexical_abspath "$raw_out")"
  real_out="$(podman_desktop_real_abspath "$raw_out")"
  lexical_source="$(podman_desktop_lexical_abspath "$source_root")"
  real_source="$(podman_desktop_real_abspath "$source_root")"

  # Refuse any output directory inside the source checkout whether checked
  # lexically (catching outbound symlinks like `<repo>/target/release`) or
  # after symlink resolution (catching external symlinks pointing into `<repo>`).
  if podman_desktop_is_inside_dir "$lexical_out" "$real_source" \
    || podman_desktop_is_inside_dir "$lexical_out" "$lexical_source" \
    || podman_desktop_is_inside_dir "$real_out" "$real_source" \
    || podman_desktop_is_inside_dir "$real_out" "$lexical_source"; then
    podman_desktop_die "Output directory must be outside the source checkout (${real_source}); got: ${raw_out} (lexical=${lexical_out}, resolved=${real_out})"
  fi

  if [[ "$dry_run" != "1" ]]; then
    mkdir -p "$real_out"
  fi
  printf '%s\n' "$real_out"
}

podman_desktop_init_engine() {
  local source_root="$1"
  local dry_run="${2:-0}"

  if [[ -n "${FULLMAG_PODMAN_BIN:-}" ]]; then
    if [[ "$dry_run" == "1" ]]; then
      PODMAN_BIN="${FULLMAG_PODMAN_BIN}"
    else
      [[ -x "${FULLMAG_PODMAN_BIN}" ]] || podman_desktop_die "FULLMAG_PODMAN_BIN is not executable: ${FULLMAG_PODMAN_BIN}"
      PODMAN_BIN="${FULLMAG_PODMAN_BIN}"
    fi
  else
    PODMAN_BIN="$(command -v podman 2>/dev/null || true)"
    if [[ -z "$PODMAN_BIN" ]]; then
      podman_desktop_die "Missing required command: podman (install Podman or set FULLMAG_PODMAN_BIN)."
    fi
  fi

  PODMAN_CMD=("$PODMAN_BIN")
  PODMAN_ENGINE_MODE="local"
  PODMAN_ENGINE_URL=""

  if [[ -n "${FULLMAG_PODMAN_URL:-}" ]]; then
    PODMAN_ENGINE_MODE="remote"
    PODMAN_ENGINE_URL="${FULLMAG_PODMAN_URL}"
    PODMAN_CMD=("$PODMAN_BIN" --remote --url "$PODMAN_ENGINE_URL")
    return
  fi

  if [[ -n "${FULLMAG_PODMAN_SOCKET:-}" ]]; then
    local explicit_sock="${FULLMAG_PODMAN_SOCKET}"
    if [[ "$dry_run" != "1" && ! -S "$explicit_sock" ]]; then
      podman_desktop_die "FULLMAG_PODMAN_SOCKET does not point to an active Unix socket: ${explicit_sock}"
    fi
    PODMAN_ENGINE_MODE="remote"
    PODMAN_ENGINE_URL="unix://${explicit_sock}"
    PODMAN_CMD=("$PODMAN_BIN" --remote --url "$PODMAN_ENGINE_URL")
    return
  fi

  if [[ "${FULLMAG_PODMAN_MODE:-}" == "local" ]]; then
    return
  fi

  local main_checkout
  main_checkout="$(podman_desktop_find_main_checkout "$source_root")"
  local env_sock=""
  if [[ -f "${main_checkout}/.env" ]]; then
    env_sock="$(podman_desktop_read_env_key "${main_checkout}/.env" "FULLMAG_PODMAN_SOCKET")"
  fi

  if [[ -n "$env_sock" ]]; then
    if [[ -S "$env_sock" || "$dry_run" == "1" ]]; then
      PODMAN_ENGINE_MODE="remote"
      PODMAN_ENGINE_URL="unix://${env_sock}"
      PODMAN_CMD=("$PODMAN_BIN" --remote --url "$PODMAN_ENGINE_URL")
      return
    fi
  fi

  if [[ -n "${CONTAINER_HOST:-}" ]]; then
    PODMAN_ENGINE_MODE="remote"
    PODMAN_ENGINE_URL="${CONTAINER_HOST}"
    PODMAN_CMD=("$PODMAN_BIN" --remote --url "$PODMAN_ENGINE_URL")
  fi
}

podman_desktop_ensure_volumes() {
  local dry_run="$1"
  shift
  local vol
  for vol in "$@"; do
    if [[ "$dry_run" == "1" ]]; then
      podman_desktop_log "[dry-run] ensure volume: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" volume create "$vol")"
    else
      if ! "${PODMAN_CMD[@]}" volume exists "$vol" >/dev/null 2>&1; then
        podman_desktop_log "Creating Podman named volume: ${vol}"
        "${PODMAN_CMD[@]}" volume create "$vol" >/dev/null
      fi
    fi
  done
}

podman_desktop_ensure_image() {
  local source_root="$1"
  local stage="$2"
  local image_tag="$3"
  local skip_build="$4"
  local rebuild="$5"
  local dry_run="$6"
  local dockerfile="${source_root}/docker/linux-desktop/Dockerfile"

  if [[ "$skip_build" == "1" ]]; then
    if [[ "$dry_run" == "1" ]]; then
      podman_desktop_log "[dry-run] skipping image build (--skip-image-build), using ${image_tag}"
      return
    fi
    if ! "${PODMAN_CMD[@]}" image exists "$image_tag" >/dev/null 2>&1; then
      podman_desktop_die "Image ${image_tag} does not exist and --skip-image-build was requested."
    fi
    return
  fi

  if [[ "$rebuild" != "1" && "$dry_run" != "1" ]]; then
    if "${PODMAN_CMD[@]}" image exists "$image_tag" >/dev/null 2>&1; then
      podman_desktop_log "Reusing existing Podman image: ${image_tag} (pass --rebuild-image to rebuild)"
      return
    fi
  fi

  if [[ "$dry_run" == "1" ]]; then
    podman_desktop_log "[dry-run] build image: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" build --target "$stage" -t "$image_tag" -f "$dockerfile" "<empty-context-dir>")"
    return
  fi

  # docker/linux-desktop/Dockerfile has zero COPY/ADD instructions; use an empty
  # context directory so Podman does not archive the entire git checkout.
  local ctx_dir
  ctx_dir="$(mktemp -d "${TMPDIR:-/tmp}/fm-podman-ctx.XXXXXX")"
  PODMAN_DESKTOP_ACTIVE_CTX_DIR="$ctx_dir"
  trap podman_desktop_cleanup_ctx EXIT INT TERM
  podman_desktop_log "Building Podman image ${image_tag} (stage=${stage})..."
  local rc=0
  "${PODMAN_CMD[@]}" build --target "$stage" -t "$image_tag" -f "$dockerfile" "$ctx_dir" || rc=$?
  podman_desktop_cleanup_ctx
  trap - EXIT INT TERM
  return "$rc"
}

# Emit a shell snippet that constructs /workspace/fullmag inside the container
# from the read-only /src-ro bind mount. Only apps/desktop/src-tauri/gen is
# writable (tauri-build writes ACL schema JSONs there), plus a container-local
# copy of apps/control-room when frontend compilation is enabled.
podman_desktop_shadow_workspace_snippet() {
  local include_frontend="${1:-0}"
  cat <<'EOF'
set -euo pipefail
rm -rf /workspace/fullmag
mkdir -p /workspace/fullmag/apps/desktop/src-tauri/gen
shopt -s dotglob nullglob
for item in /src-ro/*; do
  base="$(basename "$item")"
  case "$base" in
    apps|target|node_modules|.fullmag) continue ;;
    *) ln -s "$item" "/workspace/fullmag/$base" ;;
  esac
done
for item in /src-ro/apps/*; do
  base="$(basename "$item")"
  case "$base" in
    desktop|control-room) continue ;;
    *) ln -s "$item" "/workspace/fullmag/apps/$base" ;;
  esac
done
for item in /src-ro/apps/desktop/*; do
  base="$(basename "$item")"
  if [[ "$base" != "src-tauri" ]]; then
    ln -s "$item" "/workspace/fullmag/apps/desktop/$base"
  fi
done
for item in /src-ro/apps/desktop/src-tauri/*; do
  base="$(basename "$item")"
  if [[ "$base" != "gen" ]]; then
    ln -s "$item" "/workspace/fullmag/apps/desktop/src-tauri/$base"
  fi
done
EOF
  if [[ "$include_frontend" == "1" ]]; then
    cat <<'EOF'
mkdir -p /workspace/fullmag/apps/control-room
tar -C /src-ro/apps/control-room \
  --exclude='node_modules' \
  --exclude='.next' \
  --exclude='.next-*' \
  --exclude='out' \
  -cf - . | tar -C /workspace/fullmag/apps/control-room -xf -
EOF
  else
    cat <<'EOF'
if [[ -e /src-ro/apps/control-room ]]; then
  ln -s /src-ro/apps/control-room /workspace/fullmag/apps/control-room
fi
EOF
  fi
  cat <<'EOF'
shopt -u dotglob nullglob
cd /workspace/fullmag
EOF
}
