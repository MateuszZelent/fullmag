"""Offline contract tests for the runtime-free magnetic texture project exporter."""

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
study.storage(output_dir="/opt/fullmag/script-output/private.zarr")
study.monitors.add_textures(monitor_id="textures", stage_id="drive",
    support=TextureSupportSpec(plane="xy", slice_mode="midplane", object_id="track"),
    every_s=SAMPLE_PERIOD_S, storage="tracks",
    config=TextureMonitorConfig(texture_family="skyrmion"))
'''
GENERATED = b'''# Canonical source rendered from the scene, not the original script.
study.storage(output_dir="magnetic_textures.zarr")
study.wait_for_solve(True)
study.monitors.add_textures(monitor_id="textures", stage_id="drive",
    support={"plane": "xy", "slice_mode": "midplane", "object_id": "track"},
    every_s=4e-12, storage="tracks", config={"texture_family": "skyrmion"}, analysis_device="cpu")
'''
MONITOR = {
    "monitor_id": "textures", "name": "texture", "stage_id": "drive", "object_id": "track",
    "support": {"plane": "xy", "slice_mode": "midplane"}, "every_s": 4e-12,
    "storage_policy": "tracks", "texture_family": "skyrmion", "analysis_device": "cpu",
    "config": {"texture_family": "skyrmion"},
}
SCENE = {"version": "scene.v2", "revision": 5, "scene": {"name": "test"},
         "magnetization_assets": [{"id": "mag:nanotrack", "kind": "preset_texture",
             "preset_kind": "uniform", "preset_params": {"direction": [0.0, 0.0, 1.0]}}],
         "study": {"output_storage": {"output_dir": "/opt/fullmag/script-output/private.zarr"}},
         "monitors": {"textures": [{**MONITOR, "support": {**MONITOR["support"], "object_id": "track"}}]}}
SESSION = {"session_id": "session-1", "session_epoch": "session-1:125:active", "request_scope_epoch": "scope-1"}


def archive(members):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as writer:
        for name, value in members.items():
            writer.writestr(name, json.dumps(value) if isinstance(value, dict) else value)
    return buffer.getvalue()


def project(scene, source=GENERATED, extra=None):
    members = {
        "manifest/project.json": {"format": "fullmag.project.archive.v1",
            "source": "project/source.py", "scene": "project/scene_document.json",
            "definition": "project/definition.json", "assets": [],
            "opaque_documents": ["project/provenance.json"]},
        "project/definition.json": {"project_id": "project-1"},
        "project/scene_document.json": scene,
        "project/source.py": source,
        "project/provenance.json": {"authors": [], "history": [], "runs": []},
    }
    members.update(extra or {})
    return archive(members)


def encoded(raw):
    return base64.b64encode(raw).decode()


class CanonicalSourceTests(unittest.TestCase):
    def test_repeated_wait_uses_final_workspace_intent(self):
        MODULE.verify_portable_source(GENERATED + b"study.wait_for_solve(True)\n")
        with self.assertRaises(ValueError):
            MODULE.verify_portable_source(GENERATED + b"study.wait_for_solve(False)\n")

    def test_portable_storage_omits_absent_optional_paths(self):
        scene = MODULE.portable_scene(SCENE)
        self.assertNotIn("temp_dir", scene["study"]["output_storage"])

    def test_only_empty_analysis_matches_the_scene_document_default(self):
        # SceneResource serializes the default which SceneDocument omits.
        original = MODULE.portable_scene(SCENE)
        for analysis in ({}, {"postprocessing_definitions": []}):
            with self.subTest(analysis=analysis):
                self.assertEqual(MODULE.portable_scene({**SCENE, "analysis": analysis}), original)
        for analysis in ({"postprocessing_definitions": [{"definition_id": "track-1"}]},
                         {"other": []}, {"postprocessing_definitions": None}):
            with self.subTest(analysis=analysis):
                self.assertEqual(MODULE.portable_scene({**SCENE, "analysis": analysis})["analysis"], analysis)

    def test_stage_wait_cannot_replace_workspace_intent(self):
        source = b'study.storage(output_dir="magnetic_textures.zarr")\nstudy.stages.wait_for_solve(True)\n'
        with self.assertRaises(ValueError):
            MODULE.verify_portable_source(source)


class FakeAPI:
    def __init__(self, *, live=None, changed=False, scene=None, generated=GENERATED, extra=None):
        self.live = [MONITOR] if live is None else live
        self.scene = SCENE if scene is None else scene
        self.generated = generated
        self.extra = extra
        self.changed = changed
        self.calls = []
        self.status_count = 0
        self.raw = None

    def request(self, path, *, body=None, scope=None):
        self.calls.append((path, body, scope))
        if path == "/sessions/current/status":
            self.status_count += 1
            session = dict(SESSION)
            if self.changed and self.status_count > 1:
                session["session_epoch"] = "session-1:125:terminal"
            return {"session": session}
        if path == "/sessions/current/analysis/textures":
            return {"session_id": "session-1", "session_epoch": 3, "scene_revision": 5, "monitors": self.live}
        if path == "/sessions/current/model/script":
            return {"source": SOURCE.decode(), "source_sha256": hashlib.sha256(SOURCE).hexdigest(),
                    "script_revision": 7}
        if path == "/sessions/current/model/scene":
            return self.scene
        if path == "/persistence/projects":
            assert body == {"name": "Magnetic texture tutorial"}
            return {"project_id": "project-1", "revision": 1, "archive_base64": encoded(b"new-project")}
        if path == "/persistence/projects/authoring":
            assert body["expected_project_id"] == "project-1" and body["expected_revision"] == 1
            assert body["archive_base64"] == encoded(b"new-project")
            assert "applied_source" not in body
            self.raw = project(body["scene_document"], self.generated, self.extra)
            return {"project_id": "project-1", "archive_base64": encoded(self.raw)}
        if path == "/persistence/projects/open":
            assert body["archive_base64"] == encoded(self.raw)
            return {"project_id": "project-1", "archive_base64": encoded(self.raw),
                    "mode": {"kind": "read_write"}, "authoring_scene_document": {}}
        raise AssertionError(path)


class ExportTests(unittest.TestCase):
    def test_roundtrip_without_results_or_session_mutation(self):
        for live in ([MONITOR], [{**MONITOR, "name": "Live Textures (track)"}], []):
            with self.subTest(live=bool(live)), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "textures.fms"
                api = FakeAPI(live=live)
                result = MODULE.export_project(api, output, {"textures"})
                self.assertTrue(result["active_session_preserved"])
                self.assertEqual(result["live_verified"], bool(live))
                self.assertEqual(result["monitor_ids"], ["textures"])
                self.assertEqual(output.read_bytes(), api.raw)
                self.assertEqual(result["sha256"], hashlib.sha256(output.read_bytes()).hexdigest())
                generated, scene, _ = MODULE.inspect_project(api.raw)
                self.assertEqual(generated, GENERATED)
                self.assertTrue(scene["study"]["wait_for_solve"])
                self.assertEqual(scene["study"]["output_storage"]["output_dir"], "magnetic_textures.zarr")
                self.assertNotIn(b"/opt/fullmag", generated)
                self.assertEqual([path for path, body, _ in api.calls if body is not None],
                    ["/persistence/projects", "/persistence/projects/authoring", "/persistence/projects/open"])
                self.assertTrue(all(scope for path, _, scope in api.calls if path.startswith("/sessions/current/")
                                    and path != "/sessions/current/status"))
                with self.assertRaises(FileExistsError):
                    MODULE.export_project(api, output, {"textures"})

    def test_invalid_sources_results_and_session_changes_do_not_publish(self):
        cases = [
            (FakeAPI(changed=True), {"textures"}),
            (FakeAPI(), {"missing"}),
            (FakeAPI(live=[{**MONITOR, "every_s": 8e-12}]), {"textures"}),
            (FakeAPI(extra={"objects/sha256/deadbeef": b"solver payload"}), {"textures"}),
            (FakeAPI(generated=GENERATED.replace(b"magnetic_textures.zarr", b"/private/run.zarr")), {"textures"}),
            (FakeAPI(generated=GENERATED.replace(b"wait_for_solve(True)", b"wait_for_solve(False)")), {"textures"}),
            (FakeAPI(scene={**SCENE, "revision": 6}), {"textures"}),
            (FakeAPI(scene={**SCENE, "magnetization_assets": [{"source_path": "/private/file"}]}), {"textures"}),
        ]
        for api, required in cases:
            with self.subTest(api=api, required=required), tempfile.TemporaryDirectory() as tmp:
                output = Path(tmp) / "textures.fms"
                with self.assertRaises(ValueError):
                    MODULE.export_project(api, output, required)
                self.assertFalse(output.exists())

    def test_monitor_semantics_and_static_verification(self):
        self.assertEqual(MODULE.verify_monitors(SOURCE, [MONITOR], {"textures"}), ["textures"])
        self.assertEqual(MODULE.verify_monitors(GENERATED, [MONITOR], {"textures"}), ["textures"])
        for monitor in ({**MONITOR, "every_s": 8e-12}, {**MONITOR, "object_id": "other"},
                        {**MONITOR, "texture_family": "vortex"}):
            with self.assertRaises(ValueError):
                MODULE.verify_monitors(SOURCE, [monitor], {"textures"})
        with self.assertRaises(ValueError):
            MODULE.verify_monitors(b"study.monitors.add_textures(monitor_id=dynamic())", [MONITOR], set())
        with self.assertRaises(ValueError):
            MODULE.verify_monitors(SOURCE, [], set())

    def test_authored_magnetization_presets_are_preserved_without_external_payloads(self):
        scene = MODULE.portable_scene(SCENE)
        self.assertEqual(scene["magnetization_assets"], SCENE["magnetization_assets"])
        uniform = {"id": "mag:uniform", "kind": "uniform", "value": [0, 0, 1]}
        self.assertEqual(MODULE.portable_scene({**SCENE, "magnetization_assets": [uniform]})
                         ["magnetization_assets"], [uniform])
        for asset in ({**uniform, "source_path": "/tmp/source.ovf"},
                      {"kind": "file", "source_path": "/tmp/source.ovf"},
                      {"kind": "preset_texture", "preset_kind": "uniform"}):
            with self.assertRaises(ValueError):
                MODULE.portable_scene({**SCENE, "magnetization_assets": [asset]})

    def test_archive_rejects_unexpected_members_and_assets(self):
        for extra in ({"runs/r/artifacts/field": b"data"}, {"project/assets/mesh.stl": b"mesh"},
                      {"../escape": b"bad"}):
            with self.assertRaises(ValueError):
                MODULE.inspect_project(project(SCENE, extra=extra))


if __name__ == "__main__":
    unittest.main()
