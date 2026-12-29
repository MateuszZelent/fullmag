"""Prepare task-owned mesh fixtures on a fresh CI backend."""

import argparse
import json
import time
from pathlib import Path
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit
from urllib.request import Request, urlopen

import fullmag as fm
from fullmag.client import Client
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import export_builder_draft


ROOT = Path(__file__).resolve().parents[3]
FIXTURES = {
    "woodpile": (
        ("woodpile_mesh_qa", "fem_woodpile_mesh_qa.py", ("woodpile-coupon",)),
        ("woodpile_ni_cad_28", "fem_woodpile_ni_28.py", ("woodpile-ni",)),
    ),
    "quadratic-geometry": (
        ("quadratic_geometry_qa", "fem_quadratic_geometry_qa.py", ("quadratic-cylinder",)),
    ),
    "airbox": (
        ("airbox_inspector_mixed", "airbox_inspector_mixed.py",
         ("mixed_p1_box_prism", "mixed_p1_tet_ring")),
    ),
}


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def fixture_scene(source_root, fixture):
    name, example, object_ids = fixture
    script = source_root / "examples" / example
    loaded = fm.load_problem_from_script(script, lightweight_assets=True)
    scene = build_scene_document_from_builder(export_builder_draft(loaded))
    require(tuple(obj["id"] for obj in scene["objects"]) == object_ids,
            f"Unexpected objects in {example}")
    scene["scene"]["name"] = name
    return scene


def request(origin, resource, *, body=None, scope=None, timeout=180):
    headers = {"Accept": "application/json"}
    if scope is not None:
        headers["x-fullmag-session-scope"] = scope
    payload = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        payload = json.dumps(body).encode()
    with urlopen(Request(origin + "/v2/" + resource, headers=headers, data=payload), timeout=timeout) as reply:
        return json.load(reply)


def write_fixture(origin, fixture, scene, *, current):
    name, _, object_ids = fixture
    assigned = request(origin, "sessions", body={
        "name": name, "backend": "fem", "device": "cpu",
        "precision": "double", "create_new_slot": True,
    })
    require(not assigned.get("replaced_session_scope"), "The fixture cannot replace an existing session")
    session_id = assigned["session_id"]
    session, = [row for row in request(origin, "sessions")["sessions"] if row["session_id"] == session_id]
    require(session["name"] == name and session["current"] is current and bool(session["session_scope"]),
            "The fixture current slot or session scope differs")
    path = "sessions/" + quote(session_id, safe="") + "/"
    scope = session["session_scope"]
    before = request(origin, path + "model/scene", scope=scope)
    require(before["revision"] == 0 and before.get("objects", []) == [], "The fixture slot is not empty")
    request(origin, path + "model/transactions", scope=scope,
            body={"kind": "replace_scene", "scene": scene, "base_revision": before["revision"]})
    after = request(origin, path + "model/scene", scope=scope)
    require(after["revision"] > before["revision"] and after["scene"]["name"] == name
            and tuple(obj["id"] for obj in after["objects"]) == object_ids,
            "The saved fixture differs from the authored scene")
    return session, after


def wait_for_script_coupon(origin, fixture):
    name, example, object_ids = fixture
    deadline = time.monotonic() + 180
    while time.monotonic() < deadline:
        try:
            status = request(origin, "sessions/current/status", timeout=10)
        except HTTPError as error:
            if error.code != 404:
                raise
            time.sleep(2)
            continue
        except URLError:
            time.sleep(2)
            continue
        identity = status["session"]
        script = identity.get("script")
        if script is not None:
            require(Path(script["path"]).resolve() == (ROOT / "examples" / example).resolve(),
                    "The live runner uses a different Python source")
        if (script is not None and status["lifecycle"]["commandability"] == "allowed"
                and status["solver"]["state"] in ("awaiting_command", "waiting_for_compute")):
            require(identity["name"] == name, "The active session is not the scripted QA coupon")
            sessions = request(origin, "sessions", timeout=10)["sessions"]
            require(len(sessions) == 1 and sessions[0]["session_id"] == identity["session_id"]
                    and sessions[0]["current"] is True and bool(sessions[0]["session_scope"]),
                    "Expected the dedicated script-owned session and no other slots")
            session = sessions[0]
            path = "sessions/" + quote(session["session_id"], safe="") + "/model/scene"
            scene = request(origin, path, scope=session["session_scope"], timeout=10)
            if tuple(obj["id"] for obj in scene["objects"]) == object_ids:
                require(scene["scene"]["name"] == name, "The live scene differs from the coupon")
                fields = scene["objects"][0]["object_mesh"].get("size_fields", [])
                require(not any(field["kind"] == "LocalRule" for field in fields),
                        "The scripted coupon must start without local rules")
                return session, scene
        time.sleep(2)
    raise RuntimeError("The script-owned coupon did not reach waiting for Compute")


def seed(origin, case):
    url = urlsplit(origin)
    require(url.scheme == "http" and url.hostname == "127.0.0.1" and url.port is not None
            and not url.username and not url.password and url.path in ("", "/")
            and not url.query and not url.fragment,
            "Expected the disposable loopback CI backend")
    origin = origin.rstrip("/")
    if case == "airbox":
        require(not request(origin, "sessions")["sessions"], "Airbox CI requires an empty backend")
    written = []
    for index, fixture in enumerate(FIXTURES[case]):
        if case in ("woodpile", "quadratic-geometry") and index == 0:
            session, saved = wait_for_script_coupon(origin, fixture)
        else:
            authored = fixture_scene(ROOT, fixture)
            session, saved = write_fixture(origin, fixture, authored, current=index == 0)
        record = {"name": session["name"], "session_id": session["session_id"],
                  "scene_revision": saved["revision"]}
        if case == "airbox":
            # The scratch Airbox has no mesh from Python materialization.
            with Client(origin, timeout=30, retry_budget_s=0) as client:
                client.session_scope = session["session_scope"]
                command = client.commands.submit(
                    "mesh_build", mesh_reason="shared-domain", mesh_target={"kind": "study_domain"},
                    reason=f"{case}_mesh_browser", precondition={"scene_revision": saved["revision"]},
                )
                command.wait(480)
                require(command.status == "completed", f"{session['name']} Build finished with {command.status}")
                record["mesh_build_id"] = command.command_id
        written.append(record)
    return written


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", required=True, choices=tuple(FIXTURES))
    parser.add_argument("--origin", required=True)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    require(not args.output.exists(), "Use a fresh fixture output")
    result = seed(args.origin, args.case)
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(result, file, indent=2)
        file.write("\n")
