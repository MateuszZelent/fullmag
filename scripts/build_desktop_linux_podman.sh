#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
DEFAULT_REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
# shellcheck source=scripts/podman_desktop_common.sh
source "${SCRIPT_DIR}/podman_desktop_common.sh"

usage() {
  cat <<'EOF'
Usage: scripts/build_desktop_linux_podman.sh [OPTIONS]

Build the Fullmag Linux Tauri desktop binary (`fullmag-ui`) and optional
Control Room static web bundle using Podman (no `docker` CLI required).

The source checkout is mounted strictly read-only (`/src-ro:ro`), Cargo build
outputs live in a persistent Podman named volume (`CARGO_TARGET_DIR` outside
`<repo>/target`), and exported artifacts are written outside the git checkout.

Options:
  --source-root <path>   Git checkout or worktree to build (default: repo containing this script)
  --profile <mode>       Cargo profile: release | debug (default: release)
  --skip-frontend        Skip `pnpm` Control Room static export (fast Rust-only Tauri build)
  --test                 Also run `cargo test --locked -p fullmag-desktop --bin fullmag-ui`
  --output-dir <path>    Export directory outside repo (default: $XDG_CACHE_HOME/fullmag/desktop-podman/<slug>)
  --skip-image-build     Use existing Podman image without building
  --rebuild-image        Force rebuilding the Podman builder image
  --dry-run              Print planned Podman commands and paths without executing them
  -h, --help             Show this help message

Environment overrides:
  FULLMAG_PODMAN_BIN                     Explicit path to `podman` executable
  FULLMAG_PODMAN_SOCKET                  Unix socket path for `podman --remote --url unix://...`
  FULLMAG_PODMAN_URL                     Local unix:///path/to/podman.sock URL
  FULLMAG_PODMAN_MODE=local              Force local `podman` even if `.env` defines a socket
  FULLMAG_LINUX_DESKTOP_IMAGE            Builder image tag (default: tagged with the Dockerfile digest)
  FULLMAG_PODMAN_DESKTOP_CARGO_VOLUME    Cargo registry/git cache volume
  FULLMAG_PODMAN_DESKTOP_TARGET_VOLUME   Cargo target volume
  FULLMAG_PODMAN_DESKTOP_PNPM_VOLUME     pnpm store volume
EOF
}

SOURCE_ROOT_ARG=""
PROFILE="release"
SKIP_FRONTEND=0
RUN_TESTS=0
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
    --skip-frontend)
      SKIP_FRONTEND=1
      shift
      ;;
    --test)
      RUN_TESTS=1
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
    *)
      podman_desktop_die "Unknown argument: $1 (use --help for usage)"
      ;;
  esac
done

case "$PROFILE" in
  debug|release) ;;
  *) podman_desktop_die "Unsupported --profile '${PROFILE}' (expected debug or release)." ;;
esac

if [[ "$SKIP_IMAGE_BUILD" == "1" && "$REBUILD_IMAGE" == "1" ]]; then
  podman_desktop_die "--skip-image-build and --rebuild-image cannot be combined."
fi

SOURCE_ROOT="$(podman_desktop_resolve_source_root "$SOURCE_ROOT_ARG" "$DEFAULT_REPO_ROOT")"
podman_desktop_init_identity "$SOURCE_ROOT"
OUTPUT_DIR="$(podman_desktop_resolve_output_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "" "$DRY_RUN")"
IMAGE_TAG="${FULLMAG_LINUX_DESKTOP_IMAGE:-${PODMAN_DESKTOP_DEFAULT_BUILDER_IMAGE}}"

podman_desktop_init_engine "$SOURCE_ROOT" "$DRY_RUN"

podman_desktop_log "engine=${PODMAN_ENGINE_MODE}${PODMAN_ENGINE_URL:+ (${PODMAN_ENGINE_URL})}"
podman_desktop_log "source_root=${SOURCE_ROOT} (mounted :ro)"
podman_desktop_log "profile=${PROFILE} skip_frontend=${SKIP_FRONTEND} run_tests=${RUN_TESTS}"
podman_desktop_log "image=${IMAGE_TAG} (stage=builder)"
podman_desktop_log "output_dir=${OUTPUT_DIR}"

podman_desktop_ensure_image "$SOURCE_ROOT" "builder" "$IMAGE_TAG" "$SKIP_IMAGE_BUILD" "$REBUILD_IMAGE" "$DRY_RUN"

VOLUMES_TO_CREATE=("$PODMAN_DESKTOP_CARGO_VOLUME" "$PODMAN_DESKTOP_TARGET_VOLUME")
if [[ "$SKIP_FRONTEND" == "0" ]]; then
  VOLUMES_TO_CREATE+=("$PODMAN_DESKTOP_PNPM_VOLUME")
fi
podman_desktop_ensure_volumes "$DRY_RUN" "${VOLUMES_TO_CREATE[@]}"

INCLUDE_FRONTEND=$((1 - SKIP_FRONTEND))
CARGO_PROFILE_FLAG=""
CARGO_PROFILE_SUBDIR="debug"
if [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_FLAG="--release"
  CARGO_PROFILE_SUBDIR="release"
fi

SHADOW_SNIPPET="$(podman_desktop_shadow_workspace_snippet "$INCLUDE_FRONTEND")"
CONTAINER_SCRIPT="$(cat <<EOF
${SHADOW_SNIPPET}
echo "=== Linux desktop toolchain ==="
rustc --version
cargo --version
node --version
pnpm --version
bash scripts/check_linux_desktop_deps.sh
EOF
)"

if [[ "$SKIP_FRONTEND" == "0" ]]; then
  CONTAINER_SCRIPT+="$(cat <<'EOF'

echo "=== Building Control Room static export ==="
export FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1
pnpm install --frozen-lockfile --filter @fullmag/control-room... --store-dir "${PNPM_STORE_DIR}"
pnpm --dir apps/control-room build
mkdir /out/web
cp -a apps/control-room/out/. /out/web/
python3 scripts/stage_control_room_static_runtime.py --source apps/control-room --destination /out/web
EOF
)"
fi

CONTAINER_SCRIPT+="$(cat <<EOF

echo "=== Building fullmag-ui (${PROFILE}) ==="
cargo build --locked ${CARGO_PROFILE_FLAG} -p fullmag-desktop --bin fullmag-ui
install -m 0755 "\${CARGO_TARGET_DIR}/${CARGO_PROFILE_SUBDIR}/fullmag-ui" /out/fullmag-ui
ls -lh /out/fullmag-ui
sha256sum /out/fullmag-ui
EOF
)"

if [[ "$RUN_TESTS" == "1" ]]; then
  CONTAINER_SCRIPT+="$(cat <<EOF

echo "=== Running fullmag-desktop Rust unit tests (${PROFILE}) ==="
cargo test --locked ${CARGO_PROFILE_FLAG} -p fullmag-desktop --bin fullmag-ui
EOF
)"
fi

podman_desktop_resolve_source_identity "$SOURCE_ROOT"
RUN_ARGS=(
  "${PODMAN_CMD[@]}" run --rm
  -v "${SOURCE_ROOT}:/src-ro:ro"
  -v "${PODMAN_DESKTOP_CARGO_VOLUME}:${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}:rw"
  -v "${PODMAN_DESKTOP_TARGET_VOLUME}:${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}:rw"
  -v "${OUTPUT_DIR}:/out:rw"
  -e "CARGO_HOME=${PODMAN_DESKTOP_CONTAINER_CARGO_HOME}"
  -e "CARGO_TARGET_DIR=${PODMAN_DESKTOP_CONTAINER_TARGET_DIR}"
  -e "RUSTUP_TOOLCHAIN=stable"
)
if [[ ${#PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]} -gt 0 ]]; then
  RUN_ARGS+=("${PODMAN_DESKTOP_SOURCE_IDENTITY_ENV_ARGS[@]}")
fi
if [[ "$SKIP_FRONTEND" == "0" ]]; then
  RUN_ARGS+=(
    -v "${PODMAN_DESKTOP_PNPM_VOLUME}:${PODMAN_DESKTOP_CONTAINER_PNPM_STORE}:rw"
    -e "PNPM_STORE_DIR=${PODMAN_DESKTOP_CONTAINER_PNPM_STORE}"
  )
fi
RUN_ARGS+=("$IMAGE_TAG" bash -lc "$CONTAINER_SCRIPT")

if [[ "$DRY_RUN" == "1" ]]; then
  podman_desktop_log "[dry-run] container command:"
  printf '%s\n' "$(podman_desktop_format_cmd "${RUN_ARGS[@]}")"
  exit 0
fi

"${RUN_ARGS[@]}"

podman_desktop_log "Build completed."
podman_desktop_log "Exported binary: ${OUTPUT_DIR}/fullmag-ui"
if [[ "$SKIP_FRONTEND" == "0" ]]; then
  podman_desktop_log "Exported Control Room static bundle: ${OUTPUT_DIR}/web"
fi
