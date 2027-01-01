#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
DEFAULT_REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
# shellcheck source=scripts/podman_desktop_common.sh
source "${SCRIPT_DIR}/podman_desktop_common.sh"

usage() {
  cat <<'EOF'
Usage: scripts/test_desktop_linux_podman.sh [OPTIONS]

Run Fullmag Linux Tauri desktop unit tests (`fullmag-desktop`), Cargo target
guard contract tests, and optional headless Xvfb + Fluxbox GUI startup
diagnostics using Podman (no `docker` CLI required).

Options:
  --source-root <path>      Git checkout or worktree to test (default: repo containing this script)
  --profile <mode>          Cargo profile: debug | release (default: debug)
  --filter <pattern>        Optional test name filter forwarded to `cargo test`
  --skip-rust-tests         Skip Rust/Python unit tests (for GUI diagnostic runs only)
  --gui-diag                Launch built `fullmag-ui` under Xvfb + Fluxbox + dbus-run-session
  --ui-url <url>            Optional `FULLMAG_UI_URL` for `--gui-diag` (e.g. http://127.0.0.1:3297/workspace/;
                            bare `http(s)://...` positional arg is also accepted with `--gui-diag`).
                            With `--ui-url`, exits non-zero if the window fails to map; without `--ui-url`,
                            runs a cold standalone startup diagnostic and reports sidecar exit details.
  --disable-dmabuf          Set `WEBKIT_DISABLE_DMABUF_RENDERER=1` during `--gui-diag`
  --software-gl             Set `LIBGL_ALWAYS_SOFTWARE=1` during `--gui-diag` (default: enabled)
  --no-software-gl          Do not set `LIBGL_ALWAYS_SOFTWARE=1` during `--gui-diag`
  --diag-duration <secs>    Seconds to observe window after map in `--gui-diag` (default: 6)
  --screenshots             Capture early/mid/final PNG screenshots into `<output-dir>/gui-diag` during `--gui-diag`
  --output-dir <path>       Diagnostic output dir outside repo (requires `--gui-diag`;
                            default: $XDG_CACHE_HOME/fullmag/desktop-podman/<slug>/diagnostics)
  --skip-image-build        Use existing Podman image without building
  --rebuild-image           Force rebuilding the Podman image
  --dry-run                 Print planned Podman commands and paths without executing them
  -h, --help                Show this help message
EOF
}

SOURCE_ROOT_ARG=""
PROFILE="debug"
TEST_FILTER=""
SKIP_RUST_TESTS=0
GUI_DIAG=0
UI_URL=""
DISABLE_DMABUF=0
SOFTWARE_GL=1
DIAG_DURATION=6
CAPTURE_SCREENSHOTS=0
OUTPUT_DIR_ARG=""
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
    --filter)
      [[ $# -ge 2 ]] || podman_desktop_die "--filter requires a test name pattern."
      TEST_FILTER="$2"
      shift 2
      ;;
    --skip-rust-tests)
      SKIP_RUST_TESTS=1
      shift
      ;;
    --gui-diag)
      GUI_DIAG=1
      shift
      ;;
    --ui-url)
      [[ $# -ge 2 ]] || podman_desktop_die "--ui-url requires a URL."
      UI_URL="$2"
      shift 2
      ;;
    --disable-dmabuf)
      DISABLE_DMABUF=1
      shift
      ;;
    --software-gl)
      SOFTWARE_GL=1
      shift
      ;;
    --no-software-gl)
      SOFTWARE_GL=0
      shift
      ;;
    --diag-duration)
      [[ $# -ge 2 ]] || podman_desktop_die "--diag-duration requires a positive integer."
      DIAG_DURATION="$2"
      shift 2
      ;;
    --screenshots)
      CAPTURE_SCREENSHOTS=1
      shift
      ;;
    --output-dir)
      [[ $# -ge 2 ]] || podman_desktop_die "--output-dir requires a path argument."
      OUTPUT_DIR_ARG="$2"
      shift 2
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
      if [[ "$GUI_DIAG" == "1" && -z "$UI_URL" ]]; then
        UI_URL="$1"
        shift
      else
        podman_desktop_die "Unexpected positional URL: $1 (pass --gui-diag or --ui-url <url>)"
      fi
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

if ! [[ "$DIAG_DURATION" =~ ^[1-9][0-9]*$ ]]; then
  podman_desktop_die "--diag-duration must be a positive integer (got '${DIAG_DURATION}')."
fi

if [[ "$SKIP_IMAGE_BUILD" == "1" && "$REBUILD_IMAGE" == "1" ]]; then
  podman_desktop_die "--skip-image-build and --rebuild-image cannot be combined."
fi

if [[ "$SKIP_RUST_TESTS" == "1" && "$GUI_DIAG" == "0" ]]; then
  podman_desktop_die "Nothing to run: --skip-rust-tests requires --gui-diag."
fi

if [[ -n "$UI_URL" && "$GUI_DIAG" == "0" ]]; then
  podman_desktop_die "--ui-url requires --gui-diag."
fi

if [[ -n "$OUTPUT_DIR_ARG" && "$GUI_DIAG" == "0" ]]; then
  podman_desktop_die "--output-dir requires --gui-diag."
fi

if [[ "$CAPTURE_SCREENSHOTS" == "1" && "$GUI_DIAG" == "0" ]]; then
  podman_desktop_die "--screenshots requires --gui-diag."
fi

SOURCE_ROOT="$(podman_desktop_resolve_source_root "$SOURCE_ROOT_ARG" "$DEFAULT_REPO_ROOT")"
podman_desktop_init_identity "$SOURCE_ROOT"
podman_desktop_init_engine "$SOURCE_ROOT" "$DRY_RUN"

STAGE="builder"
IMAGE_TAG="${FULLMAG_LINUX_DESKTOP_IMAGE:-${PODMAN_DESKTOP_DEFAULT_BUILDER_IMAGE}}"
OUTPUT_DIR=""
if [[ "$GUI_DIAG" == "1" ]]; then
  STAGE="gui-diag"
  IMAGE_TAG="${FULLMAG_LINUX_DESKTOP_GUI_IMAGE:-${PODMAN_DESKTOP_DEFAULT_GUI_IMAGE}}"
  OUTPUT_DIR="$(podman_desktop_resolve_output_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "diagnostics" "$DRY_RUN")"
fi

podman_desktop_log "engine=${PODMAN_ENGINE_MODE}${PODMAN_ENGINE_URL:+ (${PODMAN_ENGINE_URL})}"
podman_desktop_log "source_root=${SOURCE_ROOT} (mounted :ro)"
podman_desktop_log "profile=${PROFILE} skip_rust_tests=${SKIP_RUST_TESTS} gui_diag=${GUI_DIAG}"
podman_desktop_log "image=${IMAGE_TAG} (stage=${STAGE})"
if [[ -n "$OUTPUT_DIR" ]]; then
  podman_desktop_log "output_dir=${OUTPUT_DIR}"
fi

podman_desktop_ensure_image "$SOURCE_ROOT" "$STAGE" "$IMAGE_TAG" "$SKIP_IMAGE_BUILD" "$REBUILD_IMAGE" "$DRY_RUN"
podman_desktop_ensure_volumes "$DRY_RUN" "$PODMAN_DESKTOP_CARGO_VOLUME" "$PODMAN_DESKTOP_TARGET_VOLUME"

CARGO_PROFILE_FLAG=""
CARGO_PROFILE_SUBDIR="debug"
if [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_FLAG="--release"
  CARGO_PROFILE_SUBDIR="release"
fi

SHADOW_SNIPPET="$(podman_desktop_shadow_workspace_snippet 0)"
CONTAINER_SCRIPT="$(cat <<EOF
${SHADOW_SNIPPET}
echo "=== Linux desktop dependency & toolchain check ==="
rustc --version
cargo --version
bash scripts/check_linux_desktop_deps.sh
EOF
)"

if [[ "$SKIP_RUST_TESTS" == "0" ]]; then
  FILTER_ARG=""
  if [[ -n "$TEST_FILTER" ]]; then
    FILTER_ARG="-- $(printf '%q' "$TEST_FILTER")"
  fi
  CONTAINER_SCRIPT+="$(cat <<EOF

echo "=== Cargo target guard contract tests ==="
python3 -B -m unittest -v scripts/test_cargo_target_guard.py

echo "=== fullmag-desktop Rust unit tests (${PROFILE}) ==="
cargo test --locked ${CARGO_PROFILE_FLAG} -p fullmag-desktop --bin fullmag-ui ${FILTER_ARG}
EOF
)"
fi

if [[ "$GUI_DIAG" == "1" ]]; then
  CONTAINER_SCRIPT+="$(cat <<EOF

echo "=== Building fullmag-ui (${PROFILE}) for GUI diagnostic ==="
cargo build --locked ${CARGO_PROFILE_FLAG} -p fullmag-desktop --bin fullmag-ui
UI_BIN="\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag-ui"
test -x "\${UI_BIN}"

echo "=== Running headless Xvfb + Fluxbox GUI diagnostic ==="
DIAG_OUT="/out/gui-diag"
mkdir -p "\${DIAG_OUT}"
HOME_DIR="\$(mktemp -d /tmp/fm-gui-home.XXXXXX)"
DISP=":97"
XVFB_PID=""
FB_PID=""
UI_PID=""

cleanup_gui() {
  for p in "\${UI_PID}" "\${FB_PID}" "\${XVFB_PID}"; do
    if [[ -n "\${p}" ]] && kill -0 "\${p}" 2>/dev/null; then
      kill "\${p}" 2>/dev/null || true
    fi
  done
  sleep 0.3
  for p in "\${UI_PID}" "\${FB_PID}" "\${XVFB_PID}"; do
    if [[ -n "\${p}" ]] && kill -0 "\${p}" 2>/dev/null; then
      kill -9 "\${p}" 2>/dev/null || true
    fi
  done
  wait 2>/dev/null || true
  rm -rf "\${HOME_DIR}"
}
trap cleanup_gui EXIT

Xvfb "\${DISP}" -screen 0 1440x900x24 -nolisten tcp >"\${DIAG_OUT}/xvfb.log" 2>&1 &
XVFB_PID=\$!
sleep 0.5
DISPLAY="\${DISP}" HOME="\${HOME_DIR}" fluxbox -no-slit >"\${DIAG_OUT}/fluxbox.log" 2>&1 &
FB_PID=\$!
sleep 0.8

UI_ENV=(
  env -u FULLMAG_UI_URL
  "HOME=\${HOME_DIR}"
  "XDG_DATA_HOME=\${HOME_DIR}/data"
  "XDG_CACHE_HOME=\${HOME_DIR}/cache"
  "XDG_CONFIG_HOME=\${HOME_DIR}/config"
  "DISPLAY=\${DISP}"
  "GDK_BACKEND=x11"
  "GDK_SCALE=1"
  "GDK_DPI_SCALE=1"
)
if [[ "\${FM_DIAG_SOFTWARE_GL:-1}" == "1" ]]; then
  UI_ENV+=("LIBGL_ALWAYS_SOFTWARE=1")
fi
if [[ "\${FM_DIAG_DISABLE_DMABUF:-0}" == "1" ]]; then
  UI_ENV+=("WEBKIT_DISABLE_DMABUF_RENDERER=1")
fi
if [[ -n "\${FM_DIAG_UI_URL:-}" ]]; then
  UI_ENV+=("FULLMAG_UI_URL=\${FM_DIAG_UI_URL}")
fi

T_START="\$(date +%s%3N)"
"\${UI_ENV[@]}" dbus-run-session -- "\${UI_BIN}" >"\${DIAG_OUT}/ui.log" 2>&1 &
UI_PID=\$!

WIN_ID=""
UI_EXITED=0
UI_EXIT_CODE=0
for _ in \$(seq 1 160); do
  if ! kill -0 "\${UI_PID}" 2>/dev/null; then
    wait "\${UI_PID}" || UI_EXIT_CODE=\$?
    UI_EXITED=1
    break
  fi
  client_list="\$(DISPLAY="\${DISP}" xprop -root _NET_CLIENT_LIST 2>/dev/null || true)"
  win_ids="\$(printf '%s\n' "\${client_list}" | grep -oE '0x[0-9a-f]+' || true)"
  for wid in \${win_ids}; do
    name="\$(DISPLAY="\${DISP}" xprop -id "\${wid}" WM_NAME 2>/dev/null || true)"
    if [[ "\${name}" == *Fullmag* ]]; then
      WIN_ID="\${wid}"
      break
    fi
  done
  if [[ -n "\${WIN_ID}" ]]; then
    T_MAP="\$(date +%s%3N)"
    echo "gui_diag_window_id=\${WIN_ID} map_ms=\$((T_MAP - T_START))"
    break
  fi
  sleep 0.05
done

if [[ -n "\${WIN_ID}" ]]; then
  DISPLAY="\${DISP}" xwininfo -id "\${WIN_ID}" 2>/dev/null | grep -E 'Absolute|Width|Height|Map State|Depth|Visual Class' || true
  DISPLAY="\${DISP}" xprop -id "\${WIN_ID}" _MOTIF_WM_HINTS _NET_WM_STATE WM_NAME 2>/dev/null || true
  DUR="\${FM_DIAG_DURATION:-6}"
  if [[ "\${FM_DIAG_SCREENSHOTS:-0}" == "1" ]]; then
    sleep 0.25
    DISPLAY="\${DISP}" import -window root "\${DIAG_OUT}/tauri_diag_early.png" 2>/dev/null || true
    echo "screenshot_early_ms=\$((\$(date +%s%3N) - T_START))"
    MID_SLEEP=\$((DUR / 2))
    if [[ "\${MID_SLEEP}" -lt 1 ]]; then MID_SLEEP=1; fi
    sleep "\${MID_SLEEP}"
    DISPLAY="\${DISP}" import -window root "\${DIAG_OUT}/tauri_diag_mid.png" 2>/dev/null || true
    echo "screenshot_mid_ms=\$((\$(date +%s%3N) - T_START))"
    REM_SLEEP=\$((DUR - MID_SLEEP))
    if [[ "\${REM_SLEEP}" -lt 1 ]]; then REM_SLEEP=1; fi
    sleep "\${REM_SLEEP}"
    DISPLAY="\${DISP}" import -window root "\${DIAG_OUT}/tauri_diag_final.png" 2>/dev/null || true
    echo "screenshot_final_ms=\$((\$(date +%s%3N) - T_START))"
    ls -lh "\${DIAG_OUT}"/tauri_diag_*.png 2>/dev/null || true
  else
    sleep "\${DUR}"
  fi
  echo "=== WebKit/Tauri process snapshot ==="
  ps -ef | grep -E 'fullmag-ui|WebKit' | grep -v grep || true
else
  T_END="\$(date +%s%3N)"
  echo "gui_diag_window_id=NONE exited=\${UI_EXITED} exit_code=\${UI_EXIT_CODE} elapsed_ms=\$((T_END - T_START))"
fi

echo "=== UI stderr/stdout log tail ==="
tail -n 60 "\${DIAG_OUT}/ui.log" || true

if [[ -n "\${FM_DIAG_UI_URL:-}" && -z "\${WIN_ID}" ]]; then
  echo "ERROR: Expected Fullmag window to map for FULLMAG_UI_URL=\${FM_DIAG_UI_URL}" >&2
  exit 1
fi
EOF
)"
fi

podman_desktop_resolve_source_identity "$SOURCE_ROOT"
RUN_ARGS=(
  "${PODMAN_CMD[@]}" run --rm
  -v "${SOURCE_ROOT}:/src-ro:ro"
  -v "${PODMAN_DESKTOP_CARGO_VOLUME}:${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}:rw"
  -v "${PODMAN_DESKTOP_TARGET_VOLUME}:${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}:rw"
  -e "CARGO_HOME=${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}"
  -e "CARGO_TARGET_DIR=${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}"
  -e "RUSTUP_TOOLCHAIN=stable"
)
if [[ ${#PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]} -gt 0 ]]; then
  RUN_ARGS+=("${PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]}")
fi

if [[ "$GUI_DIAG" == "1" ]]; then
  RUN_ARGS+=(
    --init
    -v "${OUTPUT_DIR}:/out:rw"
    -e "FM_DIAG_UI_URL=${UI_URL}"
    -e "FM_DIAG_SOFTWARE_GL=${SOFTWARE_GL}"
    -e "FM_DIAG_DISABLE_DMABUF=${DISABLE_DMABUF}"
    -e "FM_DIAG_DURATION=${DIAG_DURATION}"
    -e "FM_DIAG_SCREENSHOTS=${CAPTURE_SCREENSHOTS}"
  )
  if [[ "$UI_URL" =~ ^https?://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]+)?(/|$) ]]; then
    RUN_ARGS+=(--network host)
  fi
fi

RUN_ARGS+=("$IMAGE_TAG" bash -lc "$CONTAINER_SCRIPT")

if [[ "$DRY_RUN" == "1" ]]; then
  podman_desktop_log "[dry-run] container command:"
  printf '%s\n' "$(podman_desktop_format_cmd "${RUN_ARGS[@]}")"
  exit 0
fi

"${RUN_ARGS[@]}"

if [[ "$GUI_DIAG" == "1" ]]; then
  podman_desktop_log "GUI diagnostic artifacts written to: ${OUTPUT_DIR}/gui-diag"
fi
