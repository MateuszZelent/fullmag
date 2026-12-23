#!/usr/bin/env bash
# Invoked as the CI-owned window client by the Fullmag UI launcher.
set -euo pipefail
cd "$GITHUB_WORKSPACE"
exec > "$ABL_EVIDENCE/browser.log" 2>&1
trap 'echo "$?" > "$ABL_EVIDENCE/browser.exit"' EXIT

case "$ABL_BACKEND" in
  woodpile) scenario=woodpile; runner=check-woodpile-browser.mjs ;;
  airbox) scenario=airbox-inspector; runner=verify-airbox-inspector.mjs ;;
  *) exit 2 ;;
esac
export CONTROL_ROOM_BROWSER_QA_SCENARIO="$scenario"
export CONTROL_ROOM_BROWSER_QA_TIMEOUT_MS=900000
export CONTROL_ROOM_BROWSER_GPU_MODE=swiftshader-webgl-requested
export CONTROL_ROOM_PUBLIC_URL="$FULLMAG_QA_URL"
export CONTROL_ROOM_URL=http://frontend:8080
export FULLMAG_MIXED_P1_DEVICE=cpu
export PYTHONPATH="scripts${PYTHONPATH:+:$PYTHONPATH}"

CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION="$(python -B -c 'from docker_dev_browser_qa import PLAYWRIGHT_VERSION; print(PLAYWRIGHT_VERSION)')"
export CONTROL_ROOM_EXPECTED_PLAYWRIGHT_VERSION
if [ "$scenario" = woodpile ]; then
  CONTROL_ROOM_WOODPILE_SOURCE_SHA256="$(python -B -c 'import json; from pathlib import Path; from docker_dev_browser_qa import _woodpile_source_sha256; print(json.dumps(_woodpile_source_sha256(Path.cwd())))')"
  export CONTROL_ROOM_WOODPILE_SOURCE_SHA256
fi

python -B tests/fixtures/mesh_browser/seed.py --case "$ABL_BACKEND" \
  --origin http://127.0.0.1:8081 --output "$ABL_EVIDENCE/fixture.json"
# Finish the cold Next.js page compilation before the browser proxy's read budget starts.
curl --silent --show-error --fail --connect-timeout 5 --max-time 180 \
  --output /dev/null --write-out 'Workspace HTTP %{http_code} in %{time_total}s\n' \
  "$CONTROL_ROOM_URL/workspace"
node "apps/control-room/scripts/$runner" > "$ABL_EVIDENCE/browser-result.json"
python -B - "$runner" <<'PY'
import hashlib
import os
import sys
from pathlib import Path

from docker_dev_browser_qa import (
    _parse_airbox_inspector_result, _parse_woodpile_result, _woodpile_source_sha256,
)


root = Path.cwd()
raw = (Path(os.environ["ABL_EVIDENCE"]) / "browser-result.json").read_bytes()
public = os.environ["CONTROL_ROOM_PUBLIC_URL"]
probe = os.environ["CONTROL_ROOM_URL"]
if os.environ["CONTROL_ROOM_BROWSER_QA_SCENARIO"] == "woodpile":
    payload = _parse_woodpile_result(raw, public, probe, _woodpile_source_sha256(root))
    if not isinstance(payload.get("nickel"), dict):
        raise RuntimeError("The live scenario omitted the full Ni fixture")
else:
    runner = root / "apps/control-room/scripts" / sys.argv[1]
    _parse_airbox_inspector_result(raw, public, probe, hashlib.sha256(runner.read_bytes()).hexdigest())
print("Validated proof from the real API, Gmsh and Chromium.")
PY
