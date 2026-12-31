#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
DEFAULT_REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
# shellcheck source=scripts/podman_desktop_common.sh
source "${SCRIPT_DIR}/podman_desktop_common.sh"

usage() {
  cat <<'EOF'
Usage: scripts/run_desktop_linux_podman.sh [OPTIONS] [http(s)://ui-url]

Build (unless --skip-build) and launch the live Fullmag Linux Tauri desktop
window (`fullmag-ui`) directly onto the host's WSLg or Linux X11/Wayland
display using Podman (zero `docker` CLI dependency).

The build container mounts the git checkout strictly read-only (`/src-ro:ro`)
with Cargo/pnpm caches in persistent Podman named volumes. The long-lived GUI
container mounts ONLY the exported artifacts/state directory and host display
socket — never the git checkout — so closing a worktree never breaks an open
Tauri window.

Launch modes:
  --standalone              Build & stage a self-contained bundle (`bin/fullmag-ui`,
                            `bin/fullmag-api`, `bin/fullmag`, static Control Room `web/`,
                            and CPU reference runtime pack) into `<run-dir>/bundle` and
                            boot the real standalone desktop app with writable `/state`.
  --ui-url <url>            Build `fullmag-ui` only (`--skip-frontend`) and attach to an
                            already running Control Room URL (bare `http(s)://...`
                            positional argument is also accepted).
  (default: auto)           Probes `http://127.0.0.1:${FULLMAG_FRONTEND_PORT:-3297}/workspace/`
                            (reading `FULLMAG_FRONTEND_PORT` from main `.env` if unset).
                            Attaches via `--ui-url` when reachable; otherwise uses `--standalone`.

Options:
  --source-root <path>      Git checkout or worktree to build (default: repo containing this script)
  --profile <mode>          Cargo profile: debug | release (default: debug)
  --skip-build              Skip building and launch previously exported artifacts from `--output-dir`
  --output-dir <path>       Export/runtime dir outside repo
                            (default: $XDG_CACHE_HOME/fullmag/desktop-podman/<slug>/run)
  --detach, -d              Run GUI container in background as `fullmag-tauri-desktop-<slug>`
  --name <container-name>   Override detached container name (default: `fullmag-tauri-desktop-<slug>`)
  --no-splash-preview       Disable `FULLMAG_DESKTOP_SPLASH_PREVIEW=1` in `--ui-url` mode
  --splash-preview          Enable `FULLMAG_DESKTOP_SPLASH_PREVIEW=1` in `--ui-url` mode (default)
  --splash-ms <ms>          Splash preview duration in ms for `--ui-url` mode (default: 3500)
  --transparent             Force `FULLMAG_SPLASH_TRANSPARENT=1`
  --opaque                  Force `FULLMAG_SPLASH_TRANSPARENT=0`
  --x11                     Force X11 display forwarding (`/tmp/.X11-unix` + `GDK_BACKEND=x11`)
  --wayland                 Force Wayland display forwarding (`WAYLAND_DISPLAY` + `GDK_BACKEND=wayland`;
                            auto-preferred on WSLg for real per-pixel transparent splash edges)
  --disable-dmabuf          Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` (auto-enabled on WSLg)
  --enable-dmabuf           Do not set `WEBKIT_DISABLE_DMABUF_RENDERER=1` even on WSLg
  --software-gl             Set `LIBGL_ALWAYS_SOFTWARE=1` (default: enabled)
  --no-software-gl          Do not set `LIBGL_ALWAYS_SOFTWARE=1`
  --skip-image-build        Use existing Podman `gui-diag` image without building
  --rebuild-image           Force rebuilding the Podman `gui-diag` image
  --dry-run                 Print planned Podman commands and paths without executing them
  -h, --help                Show this help message

Environment overrides:
  FULLMAG_PODMAN_BIN                     Explicit path to `podman` executable
  FULLMAG_PODMAN_SOCKET                  Unix socket path for `podman --remote --url unix://...`
  FULLMAG_PODMAN_URL                     Local unix:///path/to/podman.sock URL
  FULLMAG_PODMAN_MODE=local              Force local `podman` even if `.env` defines a socket
  FULLMAG_LINUX_DESKTOP_GUI_IMAGE        GUI runtime/builder image tag (takes precedence)
  FULLMAG_LINUX_DESKTOP_IMAGE            Fallback image tag override
  FULLMAG_FRONTEND_PORT                  Override loopback port probed in auto launch mode
EOF
}

SOURCE_ROOT_ARG=""
PROFILE="debug"
LAUNCH_MODE="auto"
EXPLICIT_STANDALONE=0
UI_URL=""
SKIP_BUILD=0
OUTPUT_DIR_ARG=""
DETACH=0
CONTAINER_NAME_ARG=""
SPLASH_PREVIEW=1
SPLASH_PREVIEW_EXPLICIT=0
SPLASH_MS="3500"
SPLASH_MS_EXPLICIT=0
SPLASH_TRANSPARENCY="auto"
DISPLAY_MODE="auto"
DMABUF_MODE="auto"
SOFTWARE_GL=1
SOFTWARE_GL_EXPLICIT=""
SKIP_IMAGE_BUILD=0
REBUILD_IMAGE=0
DRY_RUN=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --source-root)
      [[ $# -ge 2 ]] || podman_desktop_die "--source-root requires a path argument."
      [[ -z "$SOURCE_ROOT_ARG" && -n "$2" ]] || podman_desktop_die "--source-root must be specified only once with a non-empty path."
      SOURCE_ROOT_ARG="$2"
      shift 2
      ;;
    --profile)
      [[ $# -ge 2 ]] || podman_desktop_die "--profile requires debug or release."
      PROFILE="$2"
      shift 2
      ;;
    --standalone)
      if [[ -n "$UI_URL" ]]; then
        podman_desktop_die "--standalone and --ui-url cannot be combined."
      fi
      LAUNCH_MODE="standalone"
      EXPLICIT_STANDALONE=1
      shift
      ;;
    --ui-url)
      [[ $# -ge 2 ]] || podman_desktop_die "--ui-url requires a URL."
      if [[ "$EXPLICIT_STANDALONE" == "1" ]]; then
        podman_desktop_die "--standalone and --ui-url cannot be combined."
      fi
      [[ -z "$UI_URL" ]] || podman_desktop_die "--ui-url must be specified only once."
      UI_URL="$2"
      LAUNCH_MODE="ui-url"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --output-dir)
      [[ $# -ge 2 ]] || podman_desktop_die "--output-dir requires a path argument."
      OUTPUT_DIR_ARG="$2"
      shift 2
      ;;
    -d|--detach)
      DETACH=1
      shift
      ;;
    --name)
      [[ $# -ge 2 ]] || podman_desktop_die "--name requires a container name."
      CONTAINER_NAME_ARG="$2"
      shift 2
      ;;
    --no-splash-preview)
      SPLASH_PREVIEW=0
      SPLASH_PREVIEW_EXPLICIT=1
      shift
      ;;
    --splash-preview)
      SPLASH_PREVIEW=1
      SPLASH_PREVIEW_EXPLICIT=1
      shift
      ;;
    --splash-ms)
      [[ $# -ge 2 ]] || podman_desktop_die "--splash-ms requires a positive integer."
      SPLASH_MS="$2"
      SPLASH_MS_EXPLICIT=1
      shift 2
      ;;
    --transparent)
      if [[ "$SPLASH_TRANSPARENCY" == "opaque" ]]; then
        podman_desktop_die "--transparent and --opaque cannot be combined."
      fi
      SPLASH_TRANSPARENCY="transparent"
      shift
      ;;
    --opaque)
      if [[ "$SPLASH_TRANSPARENCY" == "transparent" ]]; then
        podman_desktop_die "--transparent and --opaque cannot be combined."
      fi
      SPLASH_TRANSPARENCY="opaque"
      shift
      ;;
    --x11)
      if [[ "$DISPLAY_MODE" == "wayland" ]]; then
        podman_desktop_die "--x11 and --wayland cannot be combined."
      fi
      DISPLAY_MODE="x11"
      shift
      ;;
    --wayland)
      if [[ "$DISPLAY_MODE" == "x11" ]]; then
        podman_desktop_die "--x11 and --wayland cannot be combined."
      fi
      DISPLAY_MODE="wayland"
      shift
      ;;
    --disable-dmabuf)
      if [[ "$DMABUF_MODE" == "enable" ]]; then
        podman_desktop_die "--disable-dmabuf and --enable-dmabuf cannot be combined."
      fi
      DMABUF_MODE="disable"
      shift
      ;;
    --enable-dmabuf)
      if [[ "$DMABUF_MODE" == "disable" ]]; then
        podman_desktop_die "--disable-dmabuf and --enable-dmabuf cannot be combined."
      fi
      DMABUF_MODE="enable"
      shift
      ;;
    --software-gl)
      if [[ "$SOFTWARE_GL_EXPLICIT" == "no" ]]; then
        podman_desktop_die "--software-gl and --no-software-gl cannot be combined."
      fi
      SOFTWARE_GL=1
      SOFTWARE_GL_EXPLICIT="yes"
      shift
      ;;
    --no-software-gl)
      if [[ "$SOFTWARE_GL_EXPLICIT" == "yes" ]]; then
        podman_desktop_die "--software-gl and --no-software-gl cannot be combined."
      fi
      SOFTWARE_GL=0
      SOFTWARE_GL_EXPLICIT="no"
      shift
      ;;
    --skip-image-build)
      SKIP_IMAGE_BUILD=1
      shift
      ;;
    --rebuild-image)
      REBUILD_IMAGE=1
      shift
      ;;
    --dry-run)
      DRY_RUN=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    http://*|https://*)
      if [[ "$EXPLICIT_STANDALONE" == "1" ]]; then
        podman_desktop_die "--standalone and positional URL cannot be combined: $1"
      fi
      [[ -z "$UI_URL" ]] || podman_desktop_die "Multiple UI URLs specified: $1"
      UI_URL="$1"
      LAUNCH_MODE="ui-url"
      shift
      ;;
    *)
      podman_desktop_die "Unknown argument: $1 (use --help for usage)"
      ;;
  esac
done

case "$PROFILE" in
  debug|release) ;;
  *) podman_desktop_die "Unsupported --profile '${PROFILE}' (expected debug or release)." ;;
esac

if ! [[ "$SPLASH_MS" =~ ^[1-9][0-9]*$ ]]; then
  podman_desktop_die "--splash-ms must be a positive integer (got '${SPLASH_MS}')."
fi

if [[ "$SKIP_IMAGE_BUILD" == "1" && "$REBUILD_IMAGE" == "1" ]]; then
  podman_desktop_die "--skip-image-build and --rebuild-image cannot be combined."
fi

if [[ "$EXPLICIT_STANDALONE" == "1" && ( "$SPLASH_PREVIEW_EXPLICIT" == "1" || "$SPLASH_MS_EXPLICIT" == "1" ) ]]; then
  podman_desktop_die "--no-splash-preview/--splash-preview/--splash-ms apply only to --ui-url mode, not --standalone."
fi

if [[ -n "$UI_URL" ]]; then
  if ! [[ "$UI_URL" =~ ^https?://[^[:space:]]+$ ]]; then
    podman_desktop_die "Invalid --ui-url (expected http(s)://... without whitespace): ${UI_URL}"
  fi
fi

if [[ -n "$CONTAINER_NAME_ARG" ]]; then
  if ! [[ "$CONTAINER_NAME_ARG" =~ ^[a-zA-Z0-9][a-zA-Z0-9_.-]*$ ]]; then
    podman_desktop_die "Invalid --name '${CONTAINER_NAME_ARG}' (expected [a-zA-Z0-9][a-zA-Z0-9_.-]*)."
  fi
fi

SOURCE_ROOT="$(podman_desktop_resolve_source_root "$SOURCE_ROOT_ARG" "$DEFAULT_REPO_ROOT")"
podman_desktop_init_identity "$SOURCE_ROOT"
podman_desktop_init_engine "$SOURCE_ROOT" "$DRY_RUN"

SLUG="$(podman_desktop_worktree_slug "$SOURCE_ROOT")"
CONTAINER_NAME="${CONTAINER_NAME_ARG:-fullmag-tauri-desktop-${SLUG}}"
IMAGE_TAG="${FULLMAG_LINUX_DESKTOP_GUI_IMAGE:-${FULLMAG_LINUX_DESKTOP_IMAGE:-${PODMAN_DESKTOP_DEFAULT_GUI_IMAGE}}}"

resolve_auto_launch_mode() {
  local port="${FULLMAG_FRONTEND_PORT:-}"
  if [[ -z "$port" ]]; then
    local main_checkout
    main_checkout="$(podman_desktop_find_main_checkout "$SOURCE_ROOT")"
    port="$(podman_desktop_read_env_key "${main_checkout}/.env" "FULLMAG_FRONTEND_PORT")"
  fi
  if ! [[ "$port" =~ ^[1-9][0-9]{0,4}$ ]] || (( port > 65535 )); then
    port="3297"
  fi
  local probe_url="http://127.0.0.1:${port}/workspace/"
  if python3 -B - "$port" <<'PY' >/dev/null 2>&1
import http.client
import sys

port = int(sys.argv[1])
conn = http.client.HTTPConnection("127.0.0.1", port, timeout=1.0)
try:
    conn.request("GET", "/workspace/")
    resp = conn.getresponse()
    sys.exit(0 if 200 <= resp.status < 400 else 1)
except Exception:
    sys.exit(1)
finally:
    conn.close()
PY
  then
    LAUNCH_MODE="ui-url"
    UI_URL="$probe_url"
    podman_desktop_log "Auto-detected reachable local Control Room frontend: ${UI_URL}"
  else
    LAUNCH_MODE="standalone"
    podman_desktop_log "No local dev frontend reachable on ${probe_url}; defaulting to --standalone"
  fi
}

if [[ "$LAUNCH_MODE" == "auto" ]]; then
  resolve_auto_launch_mode
fi

resolve_existing_run_dir() {
  local requested="${1:-}"
  local source_root="$2"
  local mode="$3"
  local dry_run="$4"
  local raw_out="$requested"
  if [[ -z "$raw_out" ]]; then
    raw_out="${XDG_CACHE_HOME:-${HOME}/.cache}/fullmag/desktop-podman/${SLUG}/run"
  fi
  python3 -B - "$raw_out" "$source_root" "$mode" "$dry_run" <<'PY'
import os
from pathlib import Path
import sys

raw, source, mode, dry = sys.argv[1:]
root = Path(source).resolve(strict=True)
lexical = Path("/" + os.path.abspath(raw).lstrip("/"))
resolved = Path(raw).resolve()
for path in (lexical, resolved):
    if path == root or root in path.parents or path in root.parents:
        sys.exit(f"Output directory must be outside the source checkout and its ancestors: {raw}")
    if ":" in str(path) or "\n" in str(path):
        sys.exit(f"Invalid output bind path: {raw!r}")

def is_disjoint_from_root(path: Path) -> bool:
    for candidate in (Path("/" + os.path.abspath(str(path)).lstrip("/")), path.resolve()):
        if candidate == root or root in candidate.parents or candidate in root.parents:
            return False
        if ":" in str(candidate) or "\n" in str(candidate):
            return False
    return True

def safe_non_symlink_chain(base: Path, *parts: str) -> Path | None:
    cur = base
    if cur.is_symlink() or not is_disjoint_from_root(cur):
        return None
    for part in parts:
        cur = cur / part
        if cur.is_symlink() or not is_disjoint_from_root(cur):
            return None
    return cur

def reject_direct_symlinks(candidate: Path) -> None:
    for rel in ("bundle", "fullmag-ui"):
        target = candidate / rel
        if target.is_symlink():
            sys.exit(f"Application bundle path must not be a symlink: {target}")
        if target.exists() and not is_disjoint_from_root(target):
            sys.exit(f"Application bundle path must resolve outside the source checkout: {target}")

def has_artifacts(candidate: Path) -> bool:
    if candidate.is_symlink() or not candidate.is_dir() or not is_disjoint_from_root(candidate):
        return False
    if mode == "standalone":
        ui = safe_non_symlink_chain(candidate, "bundle", "bin", "fullmag-ui")
        api = safe_non_symlink_chain(candidate, "bundle", "bin", "fullmag-api")
        idx = safe_non_symlink_chain(candidate, "bundle", "web", "index.html")
        return bool(
            ui is not None and ui.is_file()
            and api is not None and api.is_file()
            and idx is not None and idx.is_file()
        )
    direct_ui = safe_non_symlink_chain(candidate, "fullmag-ui")
    bundle_ui = safe_non_symlink_chain(candidate, "bundle", "bin", "fullmag-ui")
    return bool(
        (direct_ui is not None and direct_ui.is_file())
        or (bundle_ui is not None and bundle_ui.is_file())
    )

if resolved.is_dir():
    reject_direct_symlinks(resolved)

if dry == "1":
    if resolved.is_dir():
        if has_artifacts(resolved):
            print(resolved)
            sys.exit(0)
        runs = sorted(
            (p for p in resolved.glob("run.*") if p.is_dir() and not p.is_symlink() and has_artifacts(p)),
            key=lambda p: p.stat().st_mtime,
            reverse=True,
        )
        if runs:
            print(runs[0])
            sys.exit(0)
    print(resolved)
    sys.exit(0)

if not resolved.is_dir():
    sys.exit(f"--skip-build output directory does not exist: {resolved} (run without --skip-build first)")
if has_artifacts(resolved):
    print(resolved)
    sys.exit(0)
runs = sorted(
    (p for p in resolved.glob("run.*") if p.is_dir() and not p.is_symlink() and has_artifacts(p)),
    key=lambda p: p.stat().st_mtime,
    reverse=True,
)
if runs:
    print(runs[0])
    sys.exit(0)
sys.exit(
    f"--skip-build found no staged {mode} desktop artifacts under {resolved} "
    "(run without --skip-build first)"
)
PY
}

# Detect WSLg host environment.
IS_WSLG=0
if [[ -n "${WSL_DISTRO_NAME:-}" || -d /mnt/wslg ]]; then
  IS_WSLG=1
fi

DISABLE_DMABUF=0
case "$DMABUF_MODE" in
  disable) DISABLE_DMABUF=1 ;;
  enable) DISABLE_DMABUF=0 ;;
  auto)
    if [[ "$IS_WSLG" == "1" ]]; then
      DISABLE_DMABUF=1
    fi
    ;;
esac

# Resolve live display forwarding (X11 preferred; Wayland explicit or fallback)
# before allocating any run directory or starting a build.
SELECTED_DISPLAY_BACKEND=""
X11_DISPLAY_VALUE=""
X11_XAUTH_MOUNT=""
WAYLAND_SOCK_HOST=""
WAYLAND_NAME=""
DISPLAY_DRY_RUN_SIMULATED=0

try_detect_x11() {
  local disp="${DISPLAY:-}"
  [[ -n "$disp" && "$disp" != *$'\n'* ]] || return 1
  [[ -d /tmp/.X11-unix ]] || return 1
  if [[ "$disp" =~ ^:([0-9]+)(\.[0-9]+)?$ ]]; then
    local disp_num="${BASH_REMATCH[1]}"
    if [[ "$DRY_RUN" != "1" && ! -S "/tmp/.X11-unix/X${disp_num}" ]]; then
      return 1
    fi
  fi
  SELECTED_DISPLAY_BACKEND="x11"
  X11_DISPLAY_VALUE="$disp"
  if [[ -n "${XAUTHORITY:-}" && -f "${XAUTHORITY}" && -r "${XAUTHORITY}" ]]; then
    if [[ "${XAUTHORITY}" != *:* && "${XAUTHORITY}" != *$'\n'* ]]; then
      X11_XAUTH_MOUNT="${XAUTHORITY}"
    fi
  fi
  return 0
}

try_detect_wayland() {
  local wd="${WAYLAND_DISPLAY:-}"
  [[ -n "$wd" ]] || return 1
  [[ "$wd" != */* && "$wd" != *:* && "$wd" != *$'\n'* ]] || return 1
  local candidate_dir=""
  for dir in "${XDG_RUNTIME_DIR:-}" "/mnt/wslg/runtime-dir"; do
    [[ -n "$dir" && -d "$dir" ]] || continue
    if [[ -S "${dir}/${wd}" ]]; then
      candidate_dir="$dir"
      break
    fi
  done
  if [[ -z "$candidate_dir" ]]; then
    return 1
  fi
  [[ "$candidate_dir" != *:* && "$candidate_dir" != *$'\n'* ]] || return 1
  SELECTED_DISPLAY_BACKEND="wayland"
  WAYLAND_SOCK_HOST="${candidate_dir}/${wd}"
  WAYLAND_NAME="$wd"
  return 0
}

case "$DISPLAY_MODE" in
  x11)
    if ! try_detect_x11; then
      if [[ "$DRY_RUN" == "1" ]]; then
        SELECTED_DISPLAY_BACKEND="x11"
        X11_DISPLAY_VALUE="${DISPLAY:-:0}"
        DISPLAY_DRY_RUN_SIMULATED=1
      else
        podman_desktop_die "X11 display is unavailable (need DISPLAY set and socket under /tmp/.X11-unix; on WSL2 check WSLg or pass --wayland)."
      fi
    fi
    ;;
  wayland)
    if ! try_detect_wayland; then
      if [[ "$DRY_RUN" == "1" ]]; then
        SELECTED_DISPLAY_BACKEND="wayland"
        WAYLAND_NAME="${WAYLAND_DISPLAY:-wayland-0}"
        WAYLAND_SOCK_HOST="${XDG_RUNTIME_DIR:-/mnt/wslg/runtime-dir}/${WAYLAND_NAME}"
        DISPLAY_DRY_RUN_SIMULATED=1
      else
        podman_desktop_die "Wayland display socket is unavailable (need WAYLAND_DISPLAY and socket in \$XDG_RUNTIME_DIR or /mnt/wslg/runtime-dir; or pass --x11)."
      fi
    fi
    ;;
  auto)
    if [[ "$IS_WSLG" == "1" ]]; then
      # On WSLg, prefer native Weston Wayland first so WebKitGTK gets real
      # 32-bit ARGB per-pixel transparency without XWayland XWM frame margins.
      if try_detect_wayland; then
        :
      elif try_detect_x11; then
        :
      elif [[ "$DRY_RUN" == "1" ]]; then
        SELECTED_DISPLAY_BACKEND="wayland"
        WAYLAND_NAME="${WAYLAND_DISPLAY:-wayland-0}"
        WAYLAND_SOCK_HOST="${XDG_RUNTIME_DIR:-/mnt/wslg/runtime-dir}/${WAYLAND_NAME}"
        DISPLAY_DRY_RUN_SIMULATED=1
      else
        podman_desktop_die "No live Wayland or X11 display socket found (expected WAYLAND_DISPLAY + \$XDG_RUNTIME_DIR|/mnt/wslg/runtime-dir or DISPLAY + /tmp/.X11-unix/X*). Ensure WSLg is active."
      fi
    elif try_detect_x11; then
      :
    elif try_detect_wayland; then
      :
    elif [[ "$DRY_RUN" == "1" ]]; then
      SELECTED_DISPLAY_BACKEND="x11"
      X11_DISPLAY_VALUE="${DISPLAY:-:0}"
      DISPLAY_DRY_RUN_SIMULATED=1
    else
      podman_desktop_die "No live X11 or Wayland display socket found (expected DISPLAY + /tmp/.X11-unix/X* or WAYLAND_DISPLAY + \$XDG_RUNTIME_DIR|/mnt/wslg/runtime-dir). Ensure WSLg or an X11/Wayland session is active."
    fi
    ;;
esac

# Validate `--output-dir` before any Podman call without creating `run.*` yet.
if [[ "$SKIP_BUILD" == "1" ]]; then
  RUN_DIR="$(resolve_existing_run_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "$LAUNCH_MODE" "$DRY_RUN")"
else
  RUN_DIR="$(podman_desktop_resolve_output_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "run" "1")"
fi

podman_desktop_log "engine=${PODMAN_ENGINE_MODE}${PODMAN_ENGINE_URL:+ (${PODMAN_ENGINE_URL})}"
podman_desktop_log "source_root=${SOURCE_ROOT} (build-only :ro; never mounted into GUI container)"
podman_desktop_log "mode=${LAUNCH_MODE} profile=${PROFILE} skip_build=${SKIP_BUILD} detach=${DETACH}"
if [[ "$LAUNCH_MODE" == "ui-url" ]]; then
  podman_desktop_log "ui_url=${UI_URL} splash_preview=${SPLASH_PREVIEW} splash_ms=${SPLASH_MS}"
fi
podman_desktop_log "display=${SELECTED_DISPLAY_BACKEND} wslg=${IS_WSLG} disable_dmabuf=${DISABLE_DMABUF} software_gl=${SOFTWARE_GL} splash_transparency=${SPLASH_TRANSPARENCY}"
if [[ "$DISPLAY_DRY_RUN_SIMULATED" == "1" ]]; then
  podman_desktop_log "[dry-run] no live host display socket detected; simulating ${SELECTED_DISPLAY_BACKEND} forwarding"
fi
podman_desktop_log "image=${IMAGE_TAG} (stage=gui-diag)"
if [[ "$DRY_RUN" == "1" || "$SKIP_BUILD" == "1" ]]; then
  podman_desktop_log "run_dir=${RUN_DIR}"
fi

# Fail fast on detached container name collision before building images or code.
if [[ "$DETACH" == "1" && "$DRY_RUN" != "1" ]]; then
  if "${PODMAN_CMD[@]}" container exists "${CONTAINER_NAME}" >/dev/null 2>&1; then
    podman_desktop_die "Container '${CONTAINER_NAME}' already exists. Stop it first with: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" stop "${CONTAINER_NAME}") (or pass --name <other-name>)."
  fi
fi

podman_desktop_ensure_image "$SOURCE_ROOT" "gui-diag" "$IMAGE_TAG" "$SKIP_IMAGE_BUILD" "$REBUILD_IMAGE" "$DRY_RUN"

CARGO_PROFILE_FLAG=""
CARGO_PROFILE_SUBDIR="debug"
if [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_FLAG="--release"
  CARGO_PROFILE_SUBDIR="release"
fi

ACTIVE_BUILD_RUN_DIR=""
cleanup_failed_run_dir() {
  if [[ -n "${ACTIVE_BUILD_RUN_DIR:-}" && -d "${ACTIVE_BUILD_RUN_DIR}" ]]; then
    rm -rf "${ACTIVE_BUILD_RUN_DIR}"
  fi
  ACTIVE_BUILD_RUN_DIR=""
}

# Step 1: Ephemeral build & staging container (mounts checkout :ro + named cache volumes).
if [[ "$SKIP_BUILD" == "0" ]]; then
  VOLUMES_TO_CREATE=("$PODMAN_DESKTOP_CARGO_VOLUME" "$PODMAN_DESKTOP_TARGET_VOLUME")
  INCLUDE_FRONTEND=0
  if [[ "$LAUNCH_MODE" == "standalone" ]]; then
    VOLUMES_TO_CREATE+=("$PODMAN_DESKTOP_PNPM_VOLUME")
    INCLUDE_FRONTEND=1
  fi
  podman_desktop_ensure_volumes "$DRY_RUN" "${VOLUMES_TO_CREATE[@]}"
  podman_desktop_resolve_source_identity "$SOURCE_ROOT"

  if [[ "$DRY_RUN" != "1" ]]; then
    RUN_DIR="$(podman_desktop_resolve_output_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "run" "0")"
    podman_desktop_log "run_dir=${RUN_DIR}"
    ACTIVE_BUILD_RUN_DIR="$RUN_DIR"
    trap cleanup_failed_run_dir EXIT INT TERM
  fi

  SHADOW_SNIPPET="$(podman_desktop_shadow_workspace_snippet "$INCLUDE_FRONTEND")"
  HOST_GIT_SHORT="$(git -C "$SOURCE_ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo dev)"

  BUILD_SCRIPT="$(cat <<EOF
${SHADOW_SNIPPET}
echo "=== Linux desktop toolchain ==="
rustc --version
cargo --version
bash scripts/check_linux_desktop_deps.sh
EOF
)"

  if [[ "$LAUNCH_MODE" == "standalone" ]]; then
    BUILD_SCRIPT+="$(cat <<EOF

echo "=== Building standalone desktop binaries (${PROFILE}): fullmag, fullmag-api, fullmag-ui ==="
cargo build --locked ${CARGO_PROFILE_FLAG} -p fullmag-cli -p fullmag-api -p fullmag-desktop --bin fullmag --bin fullmag-api --bin fullmag-ui

echo "=== Building Control Room static export ==="
export FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1
pnpm install --frozen-lockfile --filter @fullmag/control-room... --store-dir "\${PNPM_STORE_DIR}"
pnpm --dir apps/control-room build

echo "=== Staging standalone desktop bundle into /out/bundle ==="
mkdir -p /out/bundle/bin /out/bundle/web
mkdir -p /out/state/home /out/state/data /out/state/config /out/state/state /out/state/cache /out/state/fullmag /out/state/storage /out/state/sessions
install -m 0755 "\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag-ui" /out/bundle/bin/fullmag-ui
install -m 0755 "\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag-api" /out/bundle/bin/fullmag-api
install -m 0755 "\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag" /out/bundle/bin/fullmag
cp -a apps/control-room/out/. /out/bundle/web/
python3 -B scripts/stage_control_room_static_runtime.py --source apps/control-room --destination /out/bundle/web
python3 -B scripts/ci/stage_release_runtime.py /out/bundle "local-${HOST_GIT_SHORT}" --packs-only
ls -lh /out/bundle/bin/fullmag-ui /out/bundle/bin/fullmag-api /out/bundle/bin/fullmag
EOF
)"
  else
    BUILD_SCRIPT+="$(cat <<EOF

echo "=== Building fullmag-ui (${PROFILE}, --skip-frontend) ==="
cargo build --locked ${CARGO_PROFILE_FLAG} -p fullmag-desktop --bin fullmag-ui
mkdir -p /out/bundle/bin /out/state/home /out/state/data /out/state/config /out/state/state /out/state/cache
install -m 0755 "\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag-ui" /out/bundle/bin/fullmag-ui
ls -lh /out/bundle/bin/fullmag-ui
EOF
)"
  fi

  BUILD_ARGS=(
    "${PODMAN_CMD[@]}" run --rm
    -v "${SOURCE_ROOT}:/src-ro:ro"
    -v "${PODMAN_DESKTOP_CARGO_VOLUME}:${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}:rw"
    -v "${PODMAN_DESKTOP_TARGET_VOLUME}:${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}:rw"
    -v "${RUN_DIR}:/out:rw"
    -e "CARGO_HOME=${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}"
    -e "CARGO_TARGET_DIR=${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}"
    -e "RUSTUP_TOOLCHAIN=stable"
  )
  if [[ ${#PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]} -gt 0 ]]; then
    BUILD_ARGS+=("${PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]}")
  fi
  if [[ "$LAUNCH_MODE" == "standalone" ]]; then
    BUILD_ARGS+=(
      -v "${PODMAN_DESKTOP_PNPM_VOLUME}:${PODMAN_DESKTOP_CONTAINER_PNPM_STORE}:rw"
      -e "PNPM_STORE_DIR=${PODMAN_DESKTOP_CONTAINER_PNPM_STORE}"
    )
  fi
  BUILD_ARGS+=("$IMAGE_TAG" bash -lc "$BUILD_SCRIPT")

  if [[ "$DRY_RUN" == "1" ]]; then
    podman_desktop_log "[dry-run] build container command:"
    printf '%s\n' "$(podman_desktop_format_cmd "${BUILD_ARGS[@]}")"
  else
    "${BUILD_ARGS[@]}"
    # Build succeeded; preserve RUN_DIR for the GUI container and future --skip-build runs.
    ACTIVE_BUILD_RUN_DIR=""
    trap - EXIT INT TERM
  fi
fi

# Step 2: Long-lived GUI container (mounts ONLY exported artifacts/state + host display socket).
STATE_DIR="${RUN_DIR}/state"
if [[ "$DRY_RUN" != "1" ]]; then
  if [[ -L "$STATE_DIR" ]]; then
    podman_desktop_die "State directory must not be a symlink: ${STATE_DIR}"
  fi
  mkdir -p \
    "${STATE_DIR}/home" \
    "${STATE_DIR}/data" \
    "${STATE_DIR}/config" \
    "${STATE_DIR}/state" \
    "${STATE_DIR}/cache"
  if [[ "$LAUNCH_MODE" == "standalone" ]]; then
    mkdir -p "${STATE_DIR}/fullmag" "${STATE_DIR}/storage" "${STATE_DIR}/sessions"
  fi
fi

GUI_RUN_ARGS=(
  "${PODMAN_CMD[@]}" run --rm --init --network host
  --shm-size=256m
)

if [[ "$DETACH" == "1" ]]; then
  GUI_RUN_ARGS+=(-d --name "${CONTAINER_NAME}")
fi

APP_HOST_DIR=""
APP_BINARY_IN_CONTAINER=""
if [[ "$LAUNCH_MODE" == "standalone" ]]; then
  APP_HOST_DIR="${RUN_DIR}/bundle"
  APP_BINARY_IN_CONTAINER="/app/bin/fullmag-ui"
else
  if [[ ! -L "${RUN_DIR}/bundle" && -f "${RUN_DIR}/bundle/bin/fullmag-ui" ]]; then
    APP_HOST_DIR="${RUN_DIR}/bundle"
    APP_BINARY_IN_CONTAINER="/app/bin/fullmag-ui"
  elif [[ ! -L "${RUN_DIR}/fullmag-ui" && -f "${RUN_DIR}/fullmag-ui" ]]; then
    APP_HOST_DIR="${RUN_DIR}"
    APP_BINARY_IN_CONTAINER="/app/fullmag-ui"
  else
    APP_HOST_DIR="${RUN_DIR}/bundle"
    APP_BINARY_IN_CONTAINER="/app/bin/fullmag-ui"
  fi
fi

if [[ "$DRY_RUN" != "1" ]]; then
  if [[ -L "$APP_HOST_DIR" || ! -d "$APP_HOST_DIR" ]]; then
    podman_desktop_die "Application bundle directory must be a non-symlink directory: ${APP_HOST_DIR}"
  fi
  python3 -B - "$APP_HOST_DIR" "$SOURCE_ROOT" <<'PY'
import os
from pathlib import Path
import sys

app_dir, source = sys.argv[1:]
root = Path(source).resolve(strict=True)
target = Path(app_dir)
if target.is_symlink():
    sys.exit(f"Application bundle directory must not be a symlink: {app_dir}")
for candidate in (Path("/" + os.path.abspath(app_dir).lstrip("/")), target.resolve(strict=True)):
    if candidate == root or root in candidate.parents or candidate in root.parents:
        sys.exit(f"Application bundle directory must resolve outside the source checkout: {app_dir}")
PY
fi

GUI_RUN_ARGS+=(
  -v "${APP_HOST_DIR}:/app:ro"
  -v "${STATE_DIR}:/state:rw"
  -w /state/home
  -e "HOME=/state/home"
  -e "XDG_DATA_HOME=/state/data"
  -e "XDG_CONFIG_HOME=/state/config"
  -e "XDG_STATE_HOME=/state/state"
  -e "XDG_CACHE_HOME=/state/cache"
  -e "NO_AT_BRIDGE=1"
)

if [[ "$LAUNCH_MODE" == "standalone" ]]; then
  GUI_RUN_ARGS+=(
    -e "FULLMAG_STATE_ROOT=/state/fullmag"
    -e "FULLMAG_PROJECT_STORAGE_ROOT=/state/storage"
    -e "FULLMAG_DATA_ROOT=/state/home"
    -e "FULLMAG_SESSION_FILES_ROOT=/state/sessions"
  )
else
  GUI_RUN_ARGS+=(
    -e "FULLMAG_UI_URL=${UI_URL}"
    -e "FULLMAG_DESKTOP_SPLASH_PREVIEW=${SPLASH_PREVIEW}"
  )
  if [[ "$SPLASH_PREVIEW" == "1" ]]; then
    GUI_RUN_ARGS+=(-e "FULLMAG_SPLASH_PREVIEW_MS=${SPLASH_MS}")
  fi
  if [[ -n "${FULLMAG_API_BASE:-}" ]]; then
    GUI_RUN_ARGS+=(-e "FULLMAG_API_BASE=${FULLMAG_API_BASE}")
  fi
fi

if [[ -n "${FULLMAG_LAUNCH_INTENT:-}" ]]; then
  GUI_RUN_ARGS+=(-e "FULLMAG_LAUNCH_INTENT=${FULLMAG_LAUNCH_INTENT}")
fi

if [[ "$SELECTED_DISPLAY_BACKEND" == "x11" ]]; then
  GUI_RUN_ARGS+=(
    -v "/tmp/.X11-unix:/tmp/.X11-unix:ro"
    -e "GDK_BACKEND=x11"
    -e "DISPLAY=${X11_DISPLAY_VALUE}"
  )
  if [[ -n "$X11_XAUTH_MOUNT" ]]; then
    GUI_RUN_ARGS+=(
      -v "${X11_XAUTH_MOUNT}:/tmp/.fullmag-Xauthority:ro"
      -e "XAUTHORITY=/tmp/.fullmag-Xauthority"
    )
  fi
else
  GUI_RUN_ARGS+=(
    -v "${WAYLAND_SOCK_HOST}:/tmp/fullmag-wayland/${WAYLAND_NAME}"
    -e "GDK_BACKEND=wayland"
    -e "XDG_RUNTIME_DIR=/tmp/fullmag-wayland"
    -e "WAYLAND_DISPLAY=${WAYLAND_NAME}"
  )
fi

if [[ "$IS_WSLG" == "1" ]]; then
  GUI_RUN_ARGS+=(-e "WSL_DISTRO_NAME=${WSL_DISTRO_NAME:-WSLg}")
fi

if [[ "$DISABLE_DMABUF" == "1" ]]; then
  GUI_RUN_ARGS+=(-e "WEBKIT_DISABLE_DMABUF_RENDERER=1")
fi

if [[ "$SOFTWARE_GL" == "1" ]]; then
  GUI_RUN_ARGS+=(-e "LIBGL_ALWAYS_SOFTWARE=1")
fi

case "$SPLASH_TRANSPARENCY" in
  transparent) GUI_RUN_ARGS+=(-e "FULLMAG_SPLASH_TRANSPARENT=1") ;;
  opaque) GUI_RUN_ARGS+=(-e "FULLMAG_SPLASH_TRANSPARENT=0") ;;
esac

if [[ -n "${GDK_SCALE:-}" ]]; then
  GUI_RUN_ARGS+=(-e "GDK_SCALE=${GDK_SCALE}")
fi
if [[ -n "${GDK_DPI_SCALE:-}" ]]; then
  GUI_RUN_ARGS+=(-e "GDK_DPI_SCALE=${GDK_DPI_SCALE}")
fi

GUI_RUN_ARGS+=("$IMAGE_TAG" dbus-run-session -- "$APP_BINARY_IN_CONTAINER")

if [[ "$DRY_RUN" == "1" ]]; then
  podman_desktop_log "[dry-run] gui container command:"
  printf '%s\n' "$(podman_desktop_format_cmd "${GUI_RUN_ARGS[@]}")"
  exit 0
fi

if [[ "$DETACH" == "1" ]]; then
  CONTAINER_ID="$("${GUI_RUN_ARGS[@]}")"
  podman_desktop_log "Launched Fullmag Tauri desktop in detached container."
  podman_desktop_log "container_name=${CONTAINER_NAME}"
  podman_desktop_log "container_id=${CONTAINER_ID}"
  podman_desktop_log "run_dir=${RUN_DIR}"
  podman_desktop_log "state_dir=${STATE_DIR}"
  if [[ "$LAUNCH_MODE" == "standalone" ]]; then
    podman_desktop_log "api_log=${STATE_DIR}/fullmag/logs/fullmag-api.log"
  fi
  podman_desktop_log "Logs: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" logs -f "${CONTAINER_NAME}")"
  podman_desktop_log "Stop: $(podman_desktop_format_cmd "${PODMAN_CMD[@]}" stop "${CONTAINER_NAME}")"
else
  podman_desktop_log "Launching Fullmag Tauri desktop on ${SELECTED_DISPLAY_BACKEND} display..."
  exec "${GUI_RUN_ARGS[@]}"
fi
