#!/usr/bin/env bash
# Sync versioned FullMag forum plugin, theme, manifest, and provisioning script
# to the Discourse host shared directory before `./launcher rebuild app`.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FORUM_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
TARGET_DIR="${1:-/var/discourse/shared/standalone/fullmag}"

if [[ "${TARGET_DIR}" != /* ]]; then
  echo "Target directory must be an absolute path: ${TARGET_DIR}" >&2
  exit 1
fi

mkdir -p "${TARGET_DIR}/config" "${TARGET_DIR}/plugins" "${TARGET_DIR}/scripts" "${TARGET_DIR}/theme"

cp -f "${FORUM_ROOT}/config/forum-manifest.json" "${TARGET_DIR}/config/forum-manifest.json"
cp -f "${FORUM_ROOT}/scripts/provision.rb" "${TARGET_DIR}/scripts/provision.rb"

rm -rf "${TARGET_DIR}/plugins/discourse-fullmag-orcid"
cp -R "${FORUM_ROOT}/plugins/discourse-fullmag-orcid" "${TARGET_DIR}/plugins/discourse-fullmag-orcid"

rm -rf "${TARGET_DIR}/theme/fullmag-discourse-theme"
cp -R "${FORUM_ROOT}/theme/fullmag-discourse-theme" "${TARGET_DIR}/theme/fullmag-discourse-theme"

echo "Synced FullMag forum assets to ${TARGET_DIR}"
