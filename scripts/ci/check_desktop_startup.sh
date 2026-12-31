#!/usr/bin/env bash
# In pull_request workflows HEAD is GitHub's test merge. Compare its tree
# with the base parent so rebasing the branch is not required for detection.
set -euo pipefail

changes=$(git diff --name-only HEAD^1 HEAD -- apps/desktop/src-tauri scripts/ci/check_desktop_startup.sh)
if [[ -z "$changes" ]]; then
  echo "No desktop host changes."
  exit 0
fi

if [[ "$RUNNER_OS" == Linux ]]; then
  sudo apt-get update
  sudo apt-get install -y --no-install-recommends \
    pkg-config libdbus-1-dev libgtk-3-dev libwebkit2gtk-4.1-dev \
    libayatana-appindicator3-dev librsvg2-dev
fi

cargo test --locked -p fullmag-desktop --bin fullmag-ui -- \
  api_sidecar::tests desktop_acl::tests desktop_window::tests splash::tests \
  mutable_app_config_and_operator_capability_replace_and_clear_cleanly_across_retries
