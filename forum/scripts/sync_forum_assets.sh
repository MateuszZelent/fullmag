#!/usr/bin/env bash
# Sync versioned FullMag forum plugin, theme (with canonical Inter font & logo),
# manifest, and provisioning script to the Discourse host shared directory
# before `./launcher rebuild app`.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FORUM_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
TARGET_DIR="${1:-/var/discourse/shared/standalone/fullmag}"

if [[ "${TARGET_DIR}" != /* || "${TARGET_DIR}" == "/" || "${TARGET_DIR}" == *"/../"* || "${TARGET_DIR}" == *"/.." ]]; then
  echo "Target directory must be a clean non-root absolute path: ${TARGET_DIR}" >&2
  exit 1
fi

mkdir -p "${TARGET_DIR}/config" "${TARGET_DIR}/plugins" "${TARGET_DIR}/scripts" "${TARGET_DIR}/theme"

cp -f "${FORUM_ROOT}/config/forum-manifest.json" "${TARGET_DIR}/config/forum-manifest.json"
cp -f "${FORUM_ROOT}/scripts/provision.rb" "${TARGET_DIR}/scripts/provision.rb"

rm -rf "${TARGET_DIR}/plugins/discourse-fullmag-orcid"
cp -R "${FORUM_ROOT}/plugins/discourse-fullmag-orcid" "${TARGET_DIR}/plugins/discourse-fullmag-orcid"

python3 -B "${FORUM_ROOT}/scripts/package_theme.py" --output-dir "${TARGET_DIR}/theme/fullmag-discourse-theme"
python3 -B "${FORUM_ROOT}/scripts/package_theme.py" --output-zip "${TARGET_DIR}/theme/fullmag-discourse-theme.zip"

# Ensure the container's discourse user can read all synced plugin/theme files under strict host umasks
chmod -R a+rX "${TARGET_DIR}"

echo "Synced FullMag forum assets and packaged theme zip to ${TARGET_DIR}"
