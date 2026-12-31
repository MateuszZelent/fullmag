#!/usr/bin/env bash
# Sync versioned FullMag forum assets to the Discourse host shared directory.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
FORUM_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
REPO_ROOT="$(cd "${FORUM_ROOT}/.." && pwd -P)"
TARGET_DIR="${1:-/var/discourse/shared/standalone/fullmag}"

if [[ "${TARGET_DIR}" != /* || -L "${TARGET_DIR}" ]]; then
  echo "Target directory must be an absolute, non-symlink path: ${TARGET_DIR}" >&2
  exit 1
fi

TARGET_DIR="$(realpath -m -- "${TARGET_DIR}")"
if [[ "${TARGET_DIR}" == / || "${TARGET_DIR}/" == "${REPO_ROOT}/"* || "${REPO_ROOT}/" == "${TARGET_DIR}/"* ]]; then
  echo "Target must be outside the source checkout and must not contain it: ${TARGET_DIR}" >&2
  exit 1
fi

# Do not follow links in destination directories or files when copying as root.
for dir in config plugins scripts theme; do
  if [[ -L "${TARGET_DIR}/${dir}" ]]; then
    echo "Refusing symlink destination directory: ${TARGET_DIR}/${dir}" >&2
    exit 1
  fi
done
for file in config/forum-manifest.json scripts/provision.rb theme/fullmag-discourse-theme.zip; do
  if [[ -L "${TARGET_DIR}/${file}" ]]; then
    echo "Refusing symlink destination file: ${TARGET_DIR}/${file}" >&2
    exit 1
  fi
done

mkdir -p "${TARGET_DIR}/config" "${TARGET_DIR}/plugins" "${TARGET_DIR}/scripts" "${TARGET_DIR}/theme"

# Prepare every asset before changing the deployed files. Preserve staging on
# failure so an operator can recover any previous directories moved there.
STAGING_DIR="$(mktemp -d "${TARGET_DIR}/.fullmag-sync.XXXXXXXX")"
finish_sync() {
  local status=$?
  if (( status == 0 )); then
    rm -rf -- "${STAGING_DIR}"
  else
    echo "Sync failed. Inspect retained staging directory: ${STAGING_DIR}" >&2
  fi
}
trap finish_sync EXIT

cp -- "${FORUM_ROOT}/config/forum-manifest.json" "${STAGING_DIR}/forum-manifest.json"
cp -- "${FORUM_ROOT}/scripts/provision.rb" "${STAGING_DIR}/provision.rb"
cp -R -- "${FORUM_ROOT}/plugins/discourse-fullmag-orcid" "${STAGING_DIR}/discourse-fullmag-orcid"
python3 -B "${FORUM_ROOT}/scripts/package_theme.py" --output-dir "${STAGING_DIR}/fullmag-discourse-theme"
python3 -B "${FORUM_ROOT}/scripts/package_theme.py" --output-zip "${STAGING_DIR}/fullmag-discourse-theme.zip"
# Discourse must be able to read these public assets even under a restrictive umask.
chmod -R a+rX -- "${STAGING_DIR}/forum-manifest.json" "${STAGING_DIR}/provision.rb" \
  "${STAGING_DIR}/discourse-fullmag-orcid" "${STAGING_DIR}/fullmag-discourse-theme" \
  "${STAGING_DIR}/fullmag-discourse-theme.zip"

# Rename files instead of following existing hard links. Keep old directories
# in staging until all replacements have succeeded.
mv -T -- "${STAGING_DIR}/forum-manifest.json" "${TARGET_DIR}/config/forum-manifest.json"
mv -T -- "${STAGING_DIR}/provision.rb" "${TARGET_DIR}/scripts/provision.rb"
mv -T -- "${STAGING_DIR}/fullmag-discourse-theme.zip" "${TARGET_DIR}/theme/fullmag-discourse-theme.zip"
for entry in plugins/discourse-fullmag-orcid theme/fullmag-discourse-theme; do
  name="${entry##*/}"
  if [[ -e "${TARGET_DIR}/${entry}" || -L "${TARGET_DIR}/${entry}" ]]; then
    mv -T -- "${TARGET_DIR}/${entry}" "${STAGING_DIR}/previous-${name}"
  fi
  mv -T -- "${STAGING_DIR}/${name}" "${TARGET_DIR}/${entry}"
done

echo "Synced FullMag forum assets to ${TARGET_DIR}"
