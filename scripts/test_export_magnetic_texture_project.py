"""Offline contract tests for the compact magnetic texture project exporter."""

import base64
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
import zipfile

SCRIPT = Path(__file__).resolve().parent / "analysis/export_magnetic_texture_project.py"
SPEC = importlib.util.spec_from_file_location("export_magnetic_texture_project", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)

SOURCE = b'''from fullmag.model.texture_monitor import TextureSupportSpec, TextureMonitorConfig
SAMPLE_PERIOD_S = 4 * 1.0e-12
study.monitors.add_textures(monitor_id="textures", stage_id="drive",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="track"),
    every_s=SAMPLE_PERIOD_S, storage="tracks",
    config=TextureMonitorConfig(texture_family="skyrmion"))
'''
MONITOR = {
    "monitor_id": "textures", "stage_id": "drive", "object_id": "track",
    "support": {"plane": "xy", "slice_mode": "midplane"}, "every_s": 4e-12,
    "storage_policy": "tracks", "texture_family": "skyrmion",
}
SESSION = {"session_id": "session-1", "session_epoch": "session-1:125:active", "request_scope_epoch": "scope-1"}


def archive(members):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as writer:
        for name, value in members.items():
            writer.writestr(name, json.dumps(value) if isinstance(value, dict) else value)
    return buffer.getvalue()


def compact(source=SOURCE, extra=None):
    members = {
        "manifest/session.json": {"profile": "compact", "session_id": "session-1"},
        "manifest/workspace.json": {"script_ref": "project/main.py",
                                    "script_sha256": hashlib.sha256(source).hexdigest()},
        "manifest/export_profile.json": {"profile": "compact", "include_fields": "none",
                                         "include_artifacts": "none"},
        "project/main.py": source,
        "project/current_live_snapshot.json": {"live_state": None, "latest_fields": {},
                                             "field_publication_bundles": {}, "scalar_rows": [],
                                             "artifacts": []},
    }
    members.update(extra or {})
    return archive(members)


class FakeAPI:
    def __init__(self, source=SOURCE, exported=None, changed=False):
        self.source = source
        self.exported = exported if exported is not None else compact(source)
        self.changed = changed
        self.calls = []
        self.status_count = 0

    def request(self, path, *, body=None, scope=None):
        self.calls.append((path, body, scope))
        if path == "/sessions/current/status":
            self.status_count += 1
            session = dict(SESSION)
            if self.changed and self.status_count > 1:
                session["session_epoch"] = "session-1:125:terminal"
            return {"session": session}
        if path == "/sessions/current/analysis/textures":
            return {"session_id": "session-1", "session_epoch": 3, "scene_revision": 5, "monitors": [MONITOR]}
        if path == "/sessions/current/model/script":
            return {"source": self.source.decode(), "source_sha256": hashlib.sha256(self.source).hexdigest(),
                    "script_revision": 7}
        if path == "/sessions/current/persistence/exports":
            assert body == {"profile": "compact"}
            return {"session_id": "session-1", "profile": "compact",
                    "fms_base64": base64.b64encode(self.exported).decode()}
        if path == "/persistence/projects/open":
            assert body["archive_base64"] == base64.b64encode(self.exported).decode()
            opened = archive({"manifest/project.json": {"source": "project/main.py"},
                              "project/main.py": self.source})
            return {"project_id": "project-1", "archive_base64": base64.b64encode(opened).decode()}
        raise AssertionError(path)


class ExportTests(unittest.TestCase):
    def test_roundtrip_without_replacing_session_or_existing_file(self):
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "textures.fms"
            api = FakeAPI()
            result = MODULE.export_project(api, output, {"textures"})
            self.assertTrue(result["active_session_preserved"])
            self.assertEqual(result["monitor_ids"], ["textures"])
            self.assertEqual(output.read_bytes(), api.exported)
            self.assertEqual(result["sha256"], hashlib.sha256(output.read_bytes()).hexdigest())
            self.assertEqual([path for path, body, _ in api.calls if body is not None],
                             ["/sessions/current/persistence/exports", "/persistence/projects/open"])
            self.assertTrue(all(scope for path, _, scope in api.calls if path.startswith("/sessions/current/")
                                and path != "/sessions/current/status"))
            with self.assertRaises(FileExistsError):
                MODULE.export_project(api, output, {"textures"})

    def test_missing_monitors_results_and_session_change_fail_without_output(self):
        cases = [
            (FakeAPI(source=b"import fullmag\n"), {"textures"}),
            (FakeAPI(exported=compact(extra={"runs/r/artifacts/m.bin": b"data"})), {"textures"}),
            (FakeAPI(exported=compact(extra={"project/assets/mesh.stl": b"mesh"})), {"textures"}),
            (FakeAPI(changed=True), {"textures"}),
            (FakeAPI(), {"missing"}),
        ]
        for api, required in cases:
            with self.subTest(required=required), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "textures.fms"
                with self.assertRaises(ValueError):
                    MODULE.export_project(api, output, required)
                self.assertFalse(output.exists())

    def test_changed_monitor_or_script_is_rejected(self):
        with self.assertRaises(ValueError):
            MODULE.verify_monitors(SOURCE, [{**MONITOR, "every_s": 8e-12}], {"textures"})
        with self.assertRaises(ValueError):
            MODULE.verify_monitors(b"study.monitors.add_textures(monitor_id=dynamic())", [MONITOR], {"textures"})
        with tempfile.TemporaryDirectory() as tmp:
            output = Path(tmp) / "textures.fms"
            api = FakeAPI(exported=compact(SOURCE + b"# different source\n"))
            with self.assertRaisesRegex(ValueError, "differs"):
                MODULE.export_project(api, output, {"textures"})
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
