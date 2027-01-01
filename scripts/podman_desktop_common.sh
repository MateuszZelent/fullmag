#!/usr/bin/env bash
# Shared Podman helpers for Linux Tauri desktop builds, tests, and GUI diagnostics.
# Designed to operate with zero dependency on the `docker` CLI, keeping the source
# checkout strictly read-only and Cargo build outputs outside `<repo>/target`.

if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  echo "This script is a library meant to be sourced, not executed directly." >&2
  exit 2
fi

# These are release tools, independent of the development Compose projects.
# An override must stay in the dedicated namespace and match the volume's role.
podman_desktop_init_identity() {
  local source_root="$1" key digest vol
  key="$(printf '%s' "$source_root" | sha256sum | cut -c1-24)"
  digest="$(sha256sum < "$source_root/docker/linux-desktop/Dockerfile" | cut -c1-24)"
  PODMAN_DESKTOP_DEFAULT_BUILDER_IMAGE="localhost/fullmag-linux-desktop-build:ubuntu24.04-${digest}"
  PODMAN_DESKTOP_DEFAULT_GUI_IMAGE="localhost/fullmag-linux-desktop-gui-diag:ubuntu24.04-${digest}"
  PODMAN_DESKTOP_CARGO_VOLUME="${FULLMAG_PODMAN_DESKTOP_CARGO_VOLUME:-fullmag-podman-desktop-cargo-v2}"
  PODMAN_DESKTOP_PNPM_VOLUME="${FULLMAG_PODMAN_DESKTOP_PNPM_VOLUME:-fullmag-podman-desktop-pnpm-v2}"
  PODMAN_DESKTOP_TARGET_VOLUME="${FULLMAG_PODMAN_DESKTOP_TARGET_VOLUME:-fullmag-podman-desktop-target-v2-${key}}"
  PODMAN_DESKTOP_TARGET_OWNER="target-${key}"
  for vol in "$PODMAN_DESKTOP_CARGO_VOLUME" "$PODMAN_DESKTOP_PNPM_VOLUME" "$PODMAN_DESKTOP_TARGET_VOLUME"; do
    [[ "$vol" =~ ^fullmag-podman-desktop-[a-zA-Z0-9._-]+$ ]] || podman_desktop_die "Invalid desktop volume: $vol"
  done
  if [[ "$PODMAN_DESKTOP_CARGO_VOLUME" == "$PODMAN_DESKTOP_PNPM_VOLUME" ||
        "$PODMAN_DESKTOP_TARGET_VOLUME" == "$PODMAN_DESKTOP_CARGO_VOLUME" ||
        "$PODMAN_DESKTOP_TARGET_VOLUME" == "$PODMAN_DESKTOP_PNPM_VOLUME" ]]; then
    podman_desktop_die "Each desktop volume must have a distinct name."
  fi
}

PODMAN_DESKTOP_CONTAINER_CARGO_HOME="/opt/fullmag-podman/cargo-home"
PODMAN_DESKTOP_CONTAINER_TARGET_DIR="/opt/fullmag-podman/cargo-target"
PODMAN_DESKTOP_CONTAINER_PNPM_STORE="/opt/fullmag-podman/pnpm-store"

PODMAN_BIN=""
PODMAN_ENGINE_MODE=""
PODMAN_ENGINE_URL=""
PODMAN_CMD=()
PODMAN_DESKTOP_ACTIVE_CTX_DIR=""
PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS=()

# Resolve canonical source build identity on the host so `fullmag-build-info`
# inside a read-only container (especially from a git worktree whose `.git`
# pointer lies outside `/src-ro`) stamps a valid 40-hex commit and 64-hex
# snapshot SHA-256 shared identically by `fullmag`, `fullmag-api`, and
# `fullmag-ui`. Without this, `fullmag-ui` standalone sidecar attach rejects
# `commit=unknown` with an API source/contract mismatch.
podman_desktop_resolve_source_identity() {
  local source_root="$1"
  PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS=()

  if [[ -n "${FULLMAG_SOURCE_GIT_COMMIT:-}" || -n "${FULLMAG_SOURCE_WORKTREE_STATE:-}" || -n "${FULLMAG_SOURCE_SNAPSHOT_SHA256:-}" ]]; then
    if [[ "${FULLMAG_SOURCE_GIT_COMMIT:-}" =~ ^[0-9a-f]{40}$ && \
          ( "${FULLMAG_SOURCE_WORKTREE_STATE:-}" == "clean" || "${FULLMAG_SOURCE_WORKTREE_STATE:-}" == "dirty" ) && \
          "${FULLMAG_SOURCE_SNAPSHOT_SHA256:-}" =~ ^[0-9a-f]{64}$ ]]; then
      PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS=(
        -e "FULLMAG_SOURCE_GIT_COMMIT=${FULLMAG_SOURCE_GIT_COMMIT}"
        -e "FULLMAG_SOURCE_WORKTREE_STATE=${FULLMAG_SOURCE_WORKTREE_STATE}"
        -e "FULLMAG_SOURCE_SNAPSHOT_SHA256=${FULLMAG_SOURCE_SNAPSHOT_SHA256}"
      )
      return 0
    fi
    podman_desktop_die "FULLMAG_SOURCE_GIT_COMMIT (40 lowercase hex), FULLMAG_SOURCE_WORKTREE_STATE (clean|dirty), and FULLMAG_SOURCE_SNAPSHOT_SHA256 (64 lowercase hex) must be set together and valid."
  fi

  local parsed=""
  parsed="$(python3 -B - "$source_root" <<'PY' 2>/dev/null || true
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

root = Path(sys.argv[1]).resolve()

def emit(commit: str, state: str, sha: str) -> None:
    if (
        re.fullmatch(r"[0-9a-f]{40}", commit)
        and state in ("clean", "dirty")
        and re.fullmatch(r"[0-9a-f]{64}", sha)
    ):
        print(f"{commit}\t{state}\t{sha}")

helper = root / "scripts" / "capture_source_snapshot_identity.py"
if helper.is_file():
    proc = subprocess.run(
        [sys.executable, "-B", str(helper), "--repo-root", str(root), "--ignore-non-runtime-dirty"],
        capture_output=True,
        text=True,
    )
    if proc.returncode == 0 and proc.stdout.strip():
        try:
            data = json.loads(proc.stdout)
            commit = str(data.get("head_commit_full", "")).lower()
            state = "dirty" if data.get("source_snapshot_dirty") else "clean"
            sha = str(data.get("source_snapshot_sha256", "")).lower()
            emit(commit, state, sha)
            sys.exit(0)
        except Exception:
            pass

head = subprocess.run(
    ["git", "-C", str(root), "rev-parse", "--verify", "HEAD"],
    capture_output=True,
    text=True,
)
if head.returncode != 0:
    sys.exit(0)
commit = head.stdout.strip().lower()
if not re.fullmatch(r"[0-9a-f]{40}", commit):
    sys.exit(0)
status = subprocess.run(
    ["git", "-C", str(root), "status", "--porcelain", "--untracked-files=normal"],
    capture_output=True,
    text=True,
)
state = "dirty" if status.returncode == 0 and status.stdout.strip() else "clean"
diff = subprocess.run(
    ["git", "-C", str(root), "diff", "HEAD"],
    capture_output=True,
)
h = hashlib.sha256()
h.update(commit.encode("ascii"))
h.update(b"\0")
h.update(state.encode("ascii"))
h.update(b"\0")
h.update((status.stdout or "").encode("utf-8", errors="replace"))
h.update(b"\0")
h.update(diff.stdout or b"")
emit(commit, state, h.hexdigest())
PY
)"
  if [[ -n "$parsed" ]]; then
    local commit="" state="" snapshot=""
    IFS=$'\t' read -r commit state snapshot <<< "$parsed"
    if [[ "$commit" =~ ^[0-9a-f]{40}$ && ( "$state" == "clean" || "$state" == "dirty" ) && "$snapshot" =~ ^[0-9a-f]{64}$ ]]; then
      PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS=(
        -e "FULLMAG_SOURCE_GIT_COMMIT=${commit}"
        -e "FULLMAG_SOURCE_WORKTREE_STATE=${state}"
        -e "FULLMAG_SOURCE_SNAPSHOT_SHA256=${snapshot}"
      )
    fi
  fi
}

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

podman_desktop_resolve_source_root() {
  local requested="${1:-}"
  local fallback_root="$2"
  local root
  if [[ -n "$requested" ]]; then
    root="$(podman_desktop_canonical_existing_dir "$requested")"
  else
    root="$(podman_desktop_canonical_existing_dir "$fallback_root")"
  fi
  [[ "$root" != *:* && "$root" != *$'\n'* ]] || podman_desktop_die "Invalid source bind path."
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

  # Resolve the original path before normalizing '..' across symlinks.
  # Only a new per-run directory can be mounted read-write, never its parent.
  python3 -B - "$raw_out" "$source_root" "$dry_run" <<'PY'
import os
from pathlib import Path
import sys
import tempfile

raw, source, dry = sys.argv[1:]
root = Path(source).resolve(strict=True)
lexical = Path("/" + os.path.abspath(raw).lstrip("/"))
resolved = Path(raw).resolve()
for path in (lexical, resolved):
    if path == root or root in path.parents or path in root.parents:
        sys.exit(f"Output directory must be outside the source checkout and its ancestors: {raw}")
    if ":" in str(path) or "\n" in str(path):
        sys.exit(f"Invalid output bind path: {raw!r}")
if dry == "1":
    print(resolved / "run.XXXXXXXX")
else:
    resolved.mkdir(parents=True, exist_ok=True)
    if resolved.resolve(strict=True) != resolved:
        sys.exit("Output directory changed while preparing export")
    print(tempfile.mkdtemp(prefix="run.", dir=resolved))
PY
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

  # Local bind paths and per-checkout identifiers are meaningful on this host.
  # An ambient Podman connection must not redirect the local engine.
  PODMAN_ENGINE_MODE="local"
  PODMAN_ENGINE_URL=""
  PODMAN_CMD=("$PODMAN_BIN" --remote=false)
  local socket="" url="${FULLMAG_PODMAN_URL:-}" main_checkout
  if [[ -z "$url" && -n "${FULLMAG_PODMAN_SOCKET:-}" ]]; then
    url="unix://${FULLMAG_PODMAN_SOCKET}"
  fi
  if [[ -z "$url" && "${FULLMAG_PODMAN_MODE:-}" != "local" ]]; then
    main_checkout="$(podman_desktop_find_main_checkout "$source_root")"
    socket="$(podman_desktop_read_env_key "${main_checkout}/.env" "FULLMAG_PODMAN_SOCKET")"
    if [[ -n "$socket" ]]; then
      url="unix://${socket}"
    else
      url="${CONTAINER_HOST:-}"
    fi
  fi
  [[ -n "$url" ]] || return 0
  [[ "$url" == unix:///* ]] || podman_desktop_die "Desktop bind mounts require a local Unix socket."
  socket="${url#unix://}"
  if [[ "$dry_run" != "1" && ! -S "$socket" ]]; then
    podman_desktop_die "Podman Unix socket is not available: $socket"
  fi
  PODMAN_ENGINE_MODE="remote"
  PODMAN_ENGINE_URL="$url"
  PODMAN_CMD=("$PODMAN_BIN" --remote --url "$url")
}

podman_desktop_ensure_volumes() {
  local dry_run="$1"
  shift
  local vol role owner label="org.fullmag.desktop.cache"
  for vol in "$@"; do
    case "$vol" in
      "$PODMAN_DESKTOP_TARGET_VOLUME") role="$PODMAN_DESKTOP_TARGET_OWNER" ;;
      "$PODMAN_DESKTOP_CARGO_VOLUME") role="cargo" ;;
      "$PODMAN_DESKTOP_PNPM_VOLUME") role="pnpm" ;;
      *) podman_desktop_die "Unknown volume: $vol" ;;
    esac
    if [[ "$dry_run" == "1" ]]; then
      podman_desktop_log "[dry-run] ensure volume: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" volume create --label "$label=$role" "$vol")"
      continue
    fi
    if ! "${PODMAN_CMD[@]}" volume exists "$vol" >/dev/null 2>&1; then
      "${PODMAN_CMD[@]}" volume create --label "$label=$role" "$vol" >/dev/null
    fi
    owner="$("${PODMAN_CMD[@]}" volume inspect --format '{{ index .Labels "org.fullmag.desktop.cache" }}' "$vol")"
    [[ "$owner" == "$role" ]] || podman_desktop_die "Cannot verify ownership for desktop volume $vol."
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
# Cargo unlocks the target before the export. Hold this lock through packaging.
exec 9< "$CARGO_TARGET_DIR"
flock -n 9 || { echo "Another desktop operation owns this target" >&2; exit 1; }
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
