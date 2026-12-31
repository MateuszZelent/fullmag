#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
DEFAULT_REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
# shellcheck source=scripts/podman_desktop_common.sh
source "${SCRIPT_DIR}/podman_desktop_common.sh"

usage() {
  cat <<'EOF'
Usage: scripts/build_installer_linux_podman.sh [OPTIONS]

Build and package a minimal local Linux desktop portable archive (`.tar.zst`)
and self-extracting `makeself` installer (`.run`) inside Podman without
requiring the `docker` CLI and without writing into `<repo>/target` or
`<repo>/.fullmag`.

By default builds the three reference binaries (`fullmag`, `fullmag-api`,
`fullmag-ui`) and Control Room static web export inside a read-only source
mount + persistent Podman named volumes, exporting final artifacts to
`--output-dir`. This local FDM CPU reference package requires a writable
per-user directory, Python 3 for installation, and the system GTK/WebKit
libraries. It omits bundled Python, native/GPU solvers and the official
release manifest. Both partial variants require a running Control Room
and FULLMAG_UI_URL when launching the desktop application.

Options:
  --source-root <path>   Git checkout or worktree to package (default: repo containing this script)
  --output-dir <path>    Export directory outside repo (default: $XDG_CACHE_HOME/fullmag/desktop-podman/<slug>/installer)
  --ui-only              Diagnostic build without CLI/API (requires FULLMAG_UI_URL)
  --skip-frontend        Omit Control Room (requires FULLMAG_UI_URL)
  --skip-image-build     Use existing Podman image without building
  --rebuild-image        Force rebuilding the Podman builder image
  --dry-run              Print planned Podman commands and paths without executing them
  -h, --help             Show this help message
EOF
}

SOURCE_ROOT_ARG=""
OUTPUT_DIR_ARG=""
UI_ONLY=0
SKIP_FRONTEND=0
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
    --output-dir)
      [[ $# -ge 2 ]] || podman_desktop_die "--output-dir requires a path argument."
      OUTPUT_DIR_ARG="$2"
      shift 2
      ;;
    --ui-only)
      UI_ONLY=1
      shift
      ;;
    --skip-frontend)
      SKIP_FRONTEND=1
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
    *)
      podman_desktop_die "Unknown argument: $1 (use --help for usage)"
      ;;
  esac
done

if [[ "$SKIP_IMAGE_BUILD" == "1" && "$REBUILD_IMAGE" == "1" ]]; then
  podman_desktop_die "--skip-image-build and --rebuild-image cannot be combined."
fi

SOURCE_ROOT="$(podman_desktop_resolve_source_root "$SOURCE_ROOT_ARG" "$DEFAULT_REPO_ROOT")"
podman_desktop_init_identity "$SOURCE_ROOT"
OUTPUT_DIR="$(podman_desktop_resolve_output_dir "$OUTPUT_DIR_ARG" "$SOURCE_ROOT" "installer" "$DRY_RUN")"
IMAGE_TAG="${FULLMAG_LINUX_DESKTOP_IMAGE:-${PODMAN_DESKTOP_DEFAULT_BUILDER_IMAGE}}"

podman_desktop_init_engine "$SOURCE_ROOT" "$DRY_RUN"

podman_desktop_log "engine=${PODMAN_ENGINE_MODE}${PODMAN_ENGINE_URL:+ (${PODMAN_ENGINE_URL})}"
podman_desktop_log "source_root=${SOURCE_ROOT} (mounted :ro)"
EXTERNAL_UI_REQUIRED=$(( UI_ONLY || SKIP_FRONTEND ))
podman_desktop_log "ui_only=${UI_ONLY} skip_frontend=${SKIP_FRONTEND} external_ui_required=${EXTERNAL_UI_REQUIRED}"
if [[ "$EXTERNAL_UI_REQUIRED" == "1" ]]; then
  podman_desktop_log "Diagnostic package only. Set FULLMAG_UI_URL to a running Control Room before launch."
fi
podman_desktop_log "image=${IMAGE_TAG} (stage=builder)"
podman_desktop_log "output_dir=${OUTPUT_DIR}"

podman_desktop_ensure_image "$SOURCE_ROOT" "builder" "$IMAGE_TAG" "$SKIP_IMAGE_BUILD" "$REBUILD_IMAGE" "$DRY_RUN"

VOLUMES_TO_CREATE=("$PODMAN_DESKTOP_CARGO_VOLUME" "$PODMAN_DESKTOP_TARGET_VOLUME")
if [[ "$SKIP_FRONTEND" == "0" ]]; then
  VOLUMES_TO_CREATE+=("$PODMAN_DESKTOP_PNPM_VOLUME")
fi
podman_desktop_ensure_volumes "$DRY_RUN" "${VOLUMES_TO_CREATE[@]}"

INCLUDE_FRONTEND=$((1 - SKIP_FRONTEND))
SHADOW_SNIPPET="$(podman_desktop_shadow_workspace_snippet "$INCLUDE_FRONTEND")"

CARGO_BUILD_ARGS="-p fullmag-cli -p fullmag-api -p fullmag-desktop --bin fullmag --bin fullmag-api --bin fullmag-ui"
if [[ "$UI_ONLY" == "1" ]]; then
  CARGO_BUILD_ARGS="-p fullmag-desktop --bin fullmag-ui"
fi

CONTAINER_SCRIPT="$(cat <<EOF
${SHADOW_SNIPPET}
echo "=== Linux desktop installer toolchain ==="
rustc --version
cargo --version
node --version
pnpm --version
bash scripts/check_linux_desktop_deps.sh

echo "=== Building release binaries (${CARGO_BUILD_ARGS}) ==="
cargo build --locked --release ${CARGO_BUILD_ARGS}
EOF
)"

if [[ "$SKIP_FRONTEND" == "0" ]]; then
  CONTAINER_SCRIPT+="$(cat <<'EOF'

echo "=== Building Control Room static export ==="
export FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1
pnpm install --frozen-lockfile --filter @fullmag/control-room... --store-dir "${PNPM_STORE_DIR}"
pnpm --dir apps/control-room build
EOF
)"
fi

CONTAINER_SCRIPT+="$(cat <<EOF

echo "=== Staging Linux portable bundle and makeself installer ==="
STAGE_ROOT="\$(mktemp -d /tmp/fm-installer-stage.XXXXXX)"
trap 'rm -rf "\${STAGE_ROOT}"' EXIT
ARCH="\$(uname -m)"
BUNDLE_NAME="fullmag-linux-\${ARCH}-portable"
BUNDLE_DIR="\${STAGE_ROOT}/\${BUNDLE_NAME}"
mkdir -p "\${BUNDLE_DIR}/bin" "\${BUNDLE_DIR}/share/licenses" "\${BUNDLE_DIR}/.fullmag/local"

install -m 0755 "\${CARGO_TARGET_DIR}/release/fullmag-ui" "\${BUNDLE_DIR}/bin/fullmag-ui"
if [[ "${UI_ONLY}" == "0" ]]; then
  install -m 0755 "\${CARGO_TARGET_DIR}/release/fullmag" "\${BUNDLE_DIR}/bin/fullmag"
  install -m 0755 "\${CARGO_TARGET_DIR}/release/fullmag-api" "\${BUNDLE_DIR}/bin/fullmag-api"
fi

if [[ "${SKIP_FRONTEND}" == "0" ]]; then
  mkdir -p "\${BUNDLE_DIR}/web"
  cp -a apps/control-room/out/. "\${BUNDLE_DIR}/web/"
  python3 scripts/stage_control_room_static_runtime.py --source apps/control-room --destination "\${BUNDLE_DIR}/web"
  ln -s ../../web "\${BUNDLE_DIR}/.fullmag/local/web"
fi

for doc in LICENSE NOTICE CITATION.cff CITATION.bib; do
  if [[ -f "\${doc}" ]]; then
    cp -a "\${doc}" "\${BUNDLE_DIR}/share/licenses/"
  fi
done
if [[ -f apps/desktop/src-tauri/icons/icon.png ]]; then
  mkdir -p "\${BUNDLE_DIR}/share/icons"
  cp -a apps/desktop/src-tauri/icons/icon.png "\${BUNDLE_DIR}/share/icons/fullmag.png"
fi

GIT_SHA="\${FULLMAG_INSTALLER_GIT_SHA:-unknown}"
GIT_SHORT="\${FULLMAG_INSTALLER_GIT_SHORT:-dev}"
if [[ "${UI_ONLY}" == "0" ]]; then
  python3 -B scripts/ci/stage_release_runtime.py "\${BUNDLE_DIR}" "local-\${GIT_SHORT}" --packs-only
fi
BUILT_AT="\$(date -u +%Y-%m-%dT%H:%M:%SZ)"
cat >"\${BUNDLE_DIR}/share/version.json" <<VJSON
{
  "product": "fullmag",
  "artifact": "\${BUNDLE_NAME}",
  "builder": "podman",
  "external_ui_required": $([[ "$EXTERNAL_UI_REQUIRED" == "1" ]] && echo true || echo false),
  "ui_only": $([[ "$UI_ONLY" == "1" ]] && echo true || echo false),
  "git_sha": "\${GIT_SHA}",
  "git_short": "\${GIT_SHORT}",
  "built_at_utc": "\${BUILT_AT}"
}
VJSON

if [[ "${EXTERNAL_UI_REQUIRED}" == "0" ]]; then
cat >"\${BUNDLE_DIR}/share/fullmag.desktop" <<'DESKTOP'
[Desktop Entry]
Name=Fullmag
Comment=Micromagnetic simulation environment
Exec="__INSTALL_PREFIX__/bin/fullmag-ui"
Icon=__INSTALL_PREFIX__/share/icons/fullmag.png
Terminal=false
Type=Application
Categories=Science;Physics;Simulation;
DESKTOP
fi

install -m 0755 scripts/install_podman_desktop.sh "\${BUNDLE_DIR}/install.sh"

TARBALL_PATH="/out/\${BUNDLE_NAME}.tar.zst"
RUN_PATH="/out/fullmag-\${GIT_SHORT}-linux-\${ARCH}.run"
tar --zstd --exclude="\${BUNDLE_NAME}/install.sh" -cf "\${TARBALL_PATH}" -C "\${STAGE_ROOT}" "\${BUNDLE_NAME}"
makeself --zstd "\${BUNDLE_DIR}" "\${RUN_PATH}" "Fullmag \${GIT_SHORT} Installer" ./install.sh
install -m 0755 "\${BUNDLE_DIR}/bin/fullmag-ui" /out/fullmag-ui

ls -lh /out/fullmag-ui "\${TARBALL_PATH}" "\${RUN_PATH}"
sha256sum /out/fullmag-ui "\${TARBALL_PATH}" "\${RUN_PATH}"
EOF
)"

HOST_GIT_SHA="$(git -C "$SOURCE_ROOT" rev-parse HEAD 2>/dev/null || echo unknown)"
HOST_GIT_SHORT="$(git -C "$SOURCE_ROOT" rev-parse --short=12 HEAD 2>/dev/null || echo dev)"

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
  -e "FULLMAG_INSTALLER_GIT_SHA=${HOST_GIT_SHA}"
  -e "FULLMAG_INSTALLER_GIT_SHORT=${HOST_GIT_SHORT}"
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

podman_desktop_log "Installer artifacts exported to: ${OUTPUT_DIR}"
