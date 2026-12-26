#!/usr/bin/env bash
# Invoked as the CI-owned window client by the Fullmag UI launcher.
set -euo pipefail
cd "$GITHUB_WORKSPACE"
exec > "$ABL_EVIDENCE/browser.log" 2>&1
trap 'echo "$?" > "$ABL_EVIDENCE/browser.exit"' EXIT

case "$ABL_BACKEND" in
  woodpile) scenario=woodpile; runner=check-woodpile-browser.mjs ;;
  quadratic-geometry) scenario=quadratic-geometry; runner=check-quadratic-geometry-browser.mjs ;;
  airbox) scenario=airbox-inspector; runner=check-mesh-airbox-browser.mjs ;;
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
elif [ "$scenario" = quadratic-geometry ]; then
  CONTROL_ROOM_QUADRATIC_GEOMETRY_SOURCE_SHA256="$(python -B - <<'PY'
import json
from pathlib import Path
from docker_dev_browser_qa import QUADRATIC_GEOMETRY_SOURCES, _mesh_browser_source_sha256

print(json.dumps(_mesh_browser_source_sha256(Path.cwd(), QUADRATIC_GEOMETRY_SOURCES)))
PY
)"
  export CONTROL_ROOM_QUADRATIC_GEOMETRY_SOURCE_SHA256
fi

python -B tests/fixtures/mesh_browser/seed.py --case "$ABL_BACKEND" \
  --origin http://127.0.0.1:8081 --output "$ABL_EVIDENCE/fixture.json"
# Finish the cold Next.js page compilation before the browser proxy's read budget starts.
curl --silent --show-error --fail --connect-timeout 5 --max-time 180 \
  --output /dev/null --write-out 'Workspace HTTP %{http_code} in %{time_total}s\n' \
  "$CONTROL_ROOM_URL/workspace"
node "apps/control-room/scripts/$runner" > "$ABL_EVIDENCE/browser-result.json"
python -B - <<'PY'
import json
import os
from pathlib import Path

from docker_dev_browser_qa import _parse_woodpile_result, _woodpile_source_sha256


root = Path.cwd()
raw = (Path(os.environ["ABL_EVIDENCE"]) / "browser-result.json").read_bytes()
public = os.environ["CONTROL_ROOM_PUBLIC_URL"]
probe = os.environ["CONTROL_ROOM_URL"]
if os.environ["CONTROL_ROOM_BROWSER_QA_SCENARIO"] == "woodpile":
    payload = _parse_woodpile_result(raw, public, probe, _woodpile_source_sha256(root))
    if not isinstance(payload.get("nickel"), dict):
        raise RuntimeError("The live scenario omitted the full Ni fixture")
elif os.environ["CONTROL_ROOM_BROWSER_QA_SCENARIO"] == "quadratic-geometry":
    import base64
    from docker_dev_browser_qa import (
        QUADRATIC_GEOMETRY_SOURCES, _mesh_browser_source_sha256, _parse_quadratic_geometry_result,
    )

    pins = _mesh_browser_source_sha256(root, QUADRATIC_GEOMETRY_SOURCES)
    if pins != json.loads(os.environ["CONTROL_ROOM_QUADRATIC_GEOMETRY_SOURCE_SHA256"]):
        raise RuntimeError("The geometry browser sources changed during the proof")
    payload = _parse_quadratic_geometry_result(raw, public, probe, pins)
    evidence = Path(os.environ["ABL_EVIDENCE"])
    fixture, = json.loads((evidence / "fixture.json").read_bytes())
    if payload["session"]["session_id"] != fixture["session_id"]:
        raise RuntimeError("The rendered session differs from the script-owned fixture")
    for key in ("linear_canvas", "quadratic_canvas"):
        with (evidence / f"{key}.png").open("xb") as image:
            image.write(base64.b64decode(payload[key]["png_base64"], validate=True))
else:
    payload = json.loads(raw)
    if (payload.get("schema") != "fullmag.mesh-airbox-browser-proof.v1"
            or payload.get("state") != "passed"
            or payload.get("inspector", {}).get("stable") is not True
            or not all(payload.get("edges", {}).get(scope, 0) > 0
                       for scope in ("all", "prism", "ring"))
            or payload.get("writes") != []):
        raise RuntimeError("The live Airbox scenario omitted Inspector or two-object Edge evidence")
print("Validated proof from the real API, Gmsh and Chromium.")
PY
