"""Offline contract tests for the isolated magnetic-texture FMS verifier."""
import base64
import copy
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
import verify_magnetic_texture_review_archive as verify


PROOF = {"kind": "active_session", "sha256": "a" * 64, "scopeSha256": "b" * 64,
         "discretization": "fdm", "execution": "c" * 64}
SOURCE = {"session_id": "source", "session_epoch": "source@1", "request_scope_epoch": "instance:1"}


def definition(ident, schema, settings, revision=3):
    return {"definition_id": ident, "revision": revision, "module_id": verify.MODULE,
            "module_version": "1.0.0", "definition_schema": schema,
            "node_kind": verify.MODULE + ".postprocess_recipe", "label": ident,
            "data_ref": {"run_id": "run-source", "dataset_id": "dataset", "dataset_revision": "1"},
            "settings": settings}


def records():
    return [
        definition("workspace", verify.SETTINGS, {"settings": {"activeDomain": "cores"}}),
        definition("review", verify.REVIEW, {"sceneBinding": {"sourceProof": copy.deepcopy(PROOF),
                   "digest": "d" * 64, "tracks": {"old-track": "e" * 64}, "events": {}},
                   "selectedTrackIds": ["old-track"], "corrections": [], "eventIds": []}),
        definition("recipe", verify.RECIPE, {"recipe": {"resultId": "result-1", "operation": "track",
                   "sourceProof": copy.deepcopy(PROOF)}}),
    ]


def archive_for(session_id, scene, script="# Scene μ\n"):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as archive:
        archive.writestr("manifest/session.json", json.dumps({
            "format": "fullmag.session.v1", "profile": "compact", "session_id": session_id}))
        archive.writestr("project/current_live_snapshot.json", json.dumps({
            "session": {"session_id": session_id}, "scene_document": scene,
            "live_state": None, "scalar_rows": [], "latest_fields": {}}))
        archive.writestr("project/scene_document.json", json.dumps(scene))
        archive.writestr("project/main.py", script)
    return buffer.getvalue()


class FakeAPI:
    def __init__(self):
        self.owners = {"source": SOURCE}
        self.names = {"source": "Source"}
        self.current_id = "source"
        self.scene = {"source": {"revision": 8, "objects": [{"id": "disk"}]}, "target": None}
        self.defs = {"source": records(), "target": []}
        self.writes = []
        self.bad_manifest = False
        self.bad_import_epoch = False
        self.sync_result = {"written": True, "written_to": "script", "source": "# Scene μ\n",
                            "bytes_written": len("# Scene μ\n".encode()), "scene_revision": 4}
        self.archived_script = "# Scene μ\n"
        self.changed_source = False

    def request(self, path, *, body=None, scope=None):
        if path == "/sessions":
            if body is not None:
                self.writes.append(("create", body))
                assert body["create_new_slot"] and not body["replace_current"]
                self.names["target"] = body["name"]
                self.owners["target"] = {"session_id": "target", "session_epoch": "target@1",
                                         "request_scope_epoch": "instance:2"}
                self.scene["target"] = {"revision": 0}
                return {"session_id": "target"}
            return {"sessions": [{"session_id": k, "name": self.names[k], "current": k == self.current_id,
                                  "session_scope": verify.scope_header(v)} for k, v in self.owners.items()]}
        assert scope is not None, (path, body)
        owner = next((v for v in self.owners.values() if verify.scope_header(v) == scope), None)
        assert owner, "stale scope"
        sid = owner["session_id"]
        if path == verify.CURRENT + "/status":
            return {"session": owner}
        if path.endswith("/simulation/runs/current"):
            return {"session_id": "source", "run_id": "run-source", "status": "completed"}
        if path.endswith("/analysis/textures/results/result-1"):
            return {"result_id": "result-1", "operation": "track",
                    "source": {"source_kind": "active_session", "session_id": "other" if self.bad_manifest else "source",
                               "run_id": "run-source", "portable_content_sha256": PROOF["sha256"]},
                    "provenance": {"discretization": "fdm"}}
        if path.endswith("/model/scene"):
            return copy.deepcopy(self.scene[sid])
        if path.endswith("/analysis/postprocessing/definitions"):
            if body is not None:
                assert sid == "target"
                self.writes.append(("definition", body))
                assert body["expected_scene_revision"] == self.scene[sid]["revision"]
                d = copy.deepcopy(body["definition"])
                d["revision"] = 1
                self.defs[sid].append(d)
                self.scene[sid]["revision"] += 1
                return {"definition": d, "scene_revision": self.scene[sid]["revision"]}
            return {"scene_revision": self.scene[sid]["revision"], "definitions": copy.deepcopy(self.defs[sid])}
        if path.endswith("/simulation/solver/status"):
            return {"is_busy": False, "can_accept_commands": True, "run_id": None}
        if path.endswith("/simulation/commands"):
            return {"commands": []}
        if path == verify.LIVE:
            return {"subscriptions": [], "monitors": []}
        if path.endswith("/model/transactions"):
            assert sid == "target" and body["kind"] == "replace_scene"
            self.writes.append(("scene", body))
            self.scene[sid] = {**copy.deepcopy(body["scene"]), "revision": 1}
            return {"scene_revision": 1}
        if path.endswith("/model/syncs"):
            assert sid == "target" and body == {"expected_scene_revision": self.scene[sid]["revision"]}
            self.writes.append(("sync", body))
            return self.sync_result
        if path.endswith("/persistence/exports"):
            assert self.writes[-1][0] == "sync", "A new scene has no readable Python file before sync"
            assert sid == "target" and body["profile"] == "compact"
            self.writes.append(("export", body))
            scene = {**self.scene[sid], "analysis": {"postprocessing_definitions": self.defs[sid]}}
            raw = archive_for(sid, scene, self.archived_script)
            return {"session_id": sid, "profile": "compact", "size_bytes": len(raw),
                    "fms_base64": base64.b64encode(raw).decode()}
        if path.endswith("/persistence/imports"):
            assert sid == "target" and body["restore_mode"] == "visualization_only"
            self.writes.append(("import", body))
            raw = base64.b64decode(body["fms_base64"])
            with zipfile.ZipFile(io.BytesIO(raw)) as z:
                scene = json.loads(z.read("project/scene_document.json"))
            self.defs[sid] = scene.pop("analysis")["postprocessing_definitions"]
            self.scene[sid] = scene
            if not self.bad_import_epoch:
                self.owners[sid] = {**owner, "request_scope_epoch": "instance:3"}
            return {"session_id": sid, "restore_mode": "visualization_only"}
        raise AssertionError((path, body, sid))


class ReviewArchiveTests(unittest.TestCase):
    def test_roundtrip_is_scoped_and_never_solves(self):
        api = FakeAPI()
        events = []
        with tempfile.TemporaryDirectory() as tmp:
            archive = Path(tmp) / "review.fms"
            verify.verify_roundtrip(api, SOURCE, "run-source", archive,
                                    lambda event, **values: events.append((event, values)))
            self.assertTrue(archive.is_file())
        self.assertEqual([kind for kind, _ in api.writes],
                         ["create", "scene", "definition", "definition", "definition", "sync", "export", "import"])
        self.assertEqual(api.owners["source"], SOURCE)
        self.assertEqual(events[-1][0], "verified")
        self.assertFalse(events[-1][1]["field_restored"])
        self.assertFalse(events[-1][1]["ui_rebound"])
        self.assertTrue(events[-1][1]["changed_proof_rejected"])

    def test_rejects_stale_missing_or_mismatched_script_before_import(self):
        for mismatch in ({"written": False}, {"scene_revision": 3}, {"written_to": "export_copy"},
                         {"bytes_written": 1}, {"source": ""}, {"source": None}, {}):
            with self.subTest(mismatch=mismatch), tempfile.TemporaryDirectory() as tmp:
                api = FakeAPI()
                api.sync_result.update(mismatch)
                if not mismatch:
                    api.archived_script = "# stale\n"
                archive = Path(tmp) / "review.fms"
                with self.assertRaisesRegex(ValueError, "script"):
                    verify.verify_roundtrip(api, SOURCE, "run-source", archive, lambda *args, **kw: None)
                writes = [kind for kind, _ in api.writes]
                self.assertEqual("export" in writes, not mismatch)
                self.assertNotIn("import", writes)
                self.assertFalse(archive.exists())

    def test_nondefault_source_and_epoch_guard(self):
        for changed in (None, "source", "default"):
            with self.subTest(changed=changed), tempfile.TemporaryDirectory() as tmp:
                api = FakeAPI()
                api.current_id = "default"
                api.owners["default"] = {"session_id": "default", "session_epoch": "default@0",
                                         "request_scope_epoch": "instance:1"}
                api.names["default"] = "Default"

                def journal(event, **values):
                    if event == "archive_verified" and changed:
                        api.owners[changed] = dict(api.owners[changed], request_scope_epoch="other:1")

                args = (api, SOURCE, "run-source", Path(tmp) / "review.fms", journal)
                if changed:
                    with self.assertRaisesRegex(ValueError, "session changed"):
                        verify.verify_roundtrip(*args)
                    self.assertNotIn("import", [kind for kind, _ in api.writes])
                else:
                    verify.verify_roundtrip(*args)
                    self.assertEqual(api.writes[-1][0], "import")
                self.assertEqual(api.current_id, "default")

    def test_scene_presets_are_embedded_but_external_sources_are_not(self):
        preset = {"id": "mag:nanotrack", "kind": "preset_texture", "preset_kind": "uniform",
                  "preset_version": 2, "preset_params": {"direction": [0., 0., 1.]}}
        def available(asset):
            return verify.self_contained_magnetization({"magnetization_assets": [asset]})
        self.assertTrue(available(preset))
        self.assertFalse(available(dict(preset, kind="import")))
        self.assertFalse(available(dict(preset, source_path="field.ovf")))
        self.assertFalse(available(dict(preset, preset_params={"source": {"file": "field.ovf"}})))

    def test_current_alias_requires_matching_scoped_manifest(self):
        api = FakeAPI()
        scene = {"analysis": {"postprocessing_definitions": records()}}
        selected = verify.texture_records(scene, True)
        selected[verify.RECIPE]["recipe"]["data_ref"]["run_id"] = "current"
        self.assertEqual(verify.verify_source_recipe(api, SOURCE, "run-source", selected), (PROOF, "result-1"))
        api.bad_manifest = True
        with self.assertRaisesRegex(ValueError, "No matching"):
            verify.verify_source_recipe(api, SOURCE, "run-source", selected)
        api.bad_manifest = False
        selected[verify.RECIPE]["recipe"]["data_ref"]["run_id"] = "another-run"
        with self.assertRaisesRegex(ValueError, "No matching"):
            verify.verify_source_recipe(api, SOURCE, "run-source", selected)

    def test_foreign_result_rejected_before_creation(self):
        api = FakeAPI()
        api.bad_manifest = True
        with tempfile.TemporaryDirectory() as tmp, self.assertRaisesRegex(ValueError, "No matching"):
            verify.verify_roundtrip(api, SOURCE, "run-source", Path(tmp) / "review.fms", lambda *a, **k: None)
        self.assertEqual(api.writes, [])

    def test_import_must_change_request_epoch(self):
        api = FakeAPI()
        api.bad_import_epoch = True
        with tempfile.TemporaryDirectory() as tmp, self.assertRaisesRegex(ValueError, "new request epoch"):
            verify.verify_roundtrip(api, SOURCE, "run-source", Path(tmp) / "review.fms", lambda *a, **k: None)

    def test_scope_and_field_proof_are_strict(self):
        self.assertEqual(verify.parse_scope(verify.scope_header(SOURCE), "source"), SOURCE)
        with self.assertRaises(ValueError):
            verify.parse_scope(verify.scope_header(SOURCE), "other")
        self.assertTrue(verify.same_proof(PROOF, dict(PROOF)))
        self.assertFalse(verify.same_proof(PROOF, {**PROOF, "sha256": "0" * 64}))
        self.assertFalse(verify.same_proof(PROOF, {**PROOF, "discretization": "fem"}))

    def test_missing_registry_and_foreign_archive_fail_closed(self):
        with self.assertRaisesRegex(ValueError, "Source must contain"):
            verify.texture_records({"analysis": {"postprocessing_definitions": records()[:1]}}, True)
        scene = {"analysis": {"postprocessing_definitions": records()}}
        expected = verify.texture_records(scene, True)
        with self.assertRaisesRegex(ValueError, "identity"):
            verify.inspect_compact(archive_for("other", scene), "target", expected, b"# test")

    def test_output_is_exclusive(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "archive.fms"
            verify.write_new(path, b"first")
            with self.assertRaises(ValueError):
                verify.write_new(path, b"second")
            self.assertEqual(path.read_bytes(), b"first")


if __name__ == "__main__":
    unittest.main()
