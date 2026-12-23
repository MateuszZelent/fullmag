"""Prepare task-owned mesh fixtures on a fresh CI backend."""

import argparse
import json
from pathlib import Path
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
    if name == "woodpile_mesh_qa":
        mesh = scene["objects"][0]["object_mesh"]
        require(not any(field["kind"] == "LocalRule" for field in mesh["size_fields"]),
                "The coupon must start without local rules")
        # The CI backend supplies its disposable session output directory.
        storage = scene["study"]["output_storage"]
        storage.pop("output_dir", None)
        storage.pop("temp_dir", None)
    return scene


def request(origin, resource, *, body=None, scope=None):
    headers = {"Accept": "application/json"}
    if scope is not None:
        headers["x-fullmag-session-scope"] = scope
    payload = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        payload = json.dumps(body).encode()
    with urlopen(Request(origin + "/v2/" + resource, headers=headers, data=payload), timeout=180) as reply:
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


def seed(origin, case):
    url = urlsplit(origin)
    require(url.scheme == "http" and url.hostname == "127.0.0.1" and url.port is not None
            and not url.username and not url.password and url.path in ("", "/")
            and not url.query and not url.fragment,
            "Expected the disposable loopback CI backend")
    origin = origin.rstrip("/")
    require(not request(origin, "sessions")["sessions"], "Browser CI requires an empty backend")
    written = []
    for index, fixture in enumerate(FIXTURES[case]):
        authored = fixture_scene(ROOT, fixture)
        session, saved = write_fixture(origin, fixture, authored, current=index == 0)
        record = {"name": session["name"], "session_id": session["session_id"],
                  "scene_revision": saved["revision"]}
        if index == 0:
            # The desktop scratch runner attaches when it accepts the first
            # command and keeps the current session live during browser setup.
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
