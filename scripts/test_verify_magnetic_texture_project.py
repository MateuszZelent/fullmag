"""Offline checks for the isolated project verification utility."""
import hashlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
import verify_magnetic_texture_project as v
from test_export_magnetic_texture_project import project, encoded


def archive(members):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w", zipfile.ZIP_DEFLATED) as writer:
        for name, value in members.items():
            writer.writestr(name, json.dumps(value) if isinstance(value, dict) else value)
    return data.getvalue()


def session_members():
    return {
        "manifest/session.json": {"format": "fullmag.session.v1", "session_id": "session-1",
                                  "profile": "archive", "run_refs": ["runs/run-1/run_manifest.json"]},
        "project/current_live_snapshot.json": {"session": {"session_id": "session-1", "run_id": "run-1"},
                                               "scalar_rows": [{"t": 0}, {"t": 1}],
                                               "latest_fields": {"m": [1]}},
        "project/main.py": b"study = 1\n",
        "runs/run-1/run_manifest.json": {"run_id": "run-1", "status": "completed"},
    }


class VerificationTests(unittest.TestCase):
    def test_project_hash_and_scientific_identity(self):
        monitor = {"monitor_id": v.MONITOR, "name": "live", "stage_id": v.STAGE,
                   "object_id": v.OBJECT, "support": {"plane": "xy", "slice_mode": "midplane"},
                   "every_s": 2e-11, "storage_policy": "tracks", "texture_family": "skyrmion",
                   "analysis_device": "cpu"}
        source = b'''study.storage(output_dir="magnetic_textures.zarr")
study.wait_for_solve(True)
study.monitors.add_textures(monitor_id="two-cores-cpu-live-textures", name="live",
    stage_id="drive_opposing", support={"object_id":"nanotrack","plane":"xy","slice_mode":"midplane"},
    every_s=2e-11, storage="tracks", config={"texture_family":"skyrmion"}, analysis_device="cpu")
'''
        scene = {"version": "scene.v2", "study": {"requested_backend": "fdm", "requested_device": "cpu",
                 "requested_precision": "double", "wait_for_solve": True}, "monitors": {"textures": [monitor]}}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "project.fms"
            raw = project(scene, source)
            path.write_bytes(raw)
            self.assertEqual(v.selected_project(path, v.sha(raw))[3]["object_id"], v.OBJECT)
            with self.assertRaises(ValueError):
                v.selected_project(path, "0" * 64)
            scene["study"]["requested_device"] = "gpu"
            raw = project(scene, source)
            path.write_bytes(raw)
            with self.assertRaises(ValueError):
                v.selected_project(path, v.sha(raw))

    def test_storage_mapping_and_collision(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            storage, path = v.mapped_storage(root, "/opt/fullmag/script-output", "a" * 32, "/tmp/fullmag")
            self.assertEqual(path.relative_to(root).as_posix(), "magnetic_textures/qualification/project-verify-" + "a" * 32 + ".zarr")
            self.assertTrue(storage["output_dir"].endswith(path.relative_to(root).as_posix()))
            path.mkdir(parents=True)
            with self.assertRaises(FileExistsError):
                v.mapped_storage(root, "/opt/fullmag/script-output", "a" * 32, "/tmp/fullmag")
            with self.assertRaises(ValueError):
                v.mapped_storage(root, "/opt/../bad", "b" * 32, "/tmp/fullmag")

    def test_resolve_requires_completed_matching_receipts_and_stage(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "results.zarr"
            attempt = root / "run-1" / "stage-attempt-1"
            stage = attempt / "main.zarr" / "stages" / "stage_01_drive_opposing"
            stage.mkdir(parents=True)
            server_attempt = "/server/results.zarr/run-1/stage-attempt-1"
            docs = {"run.json": {"resolved_output_storage": {"run_id": "run-1-1", "output_dir": server_attempt}},
                    "fullmag-run.json": {"run_id": "run-1-1", "status": "completed"},
                    "output-storage.json": {"state": "succeeded", "resolved": {"run_id": "run-1-1", "output_dir": server_attempt}}}
            for name, doc in docs.items():
                (attempt / name).write_text(json.dumps(doc))
            (stage / "manifest.json").write_text(json.dumps({"stage_id": v.STAGE, "complete": True, "field_sample_count": 17}))
            main, remote, _ = v.resolve_result(root, "/server/results.zarr", "run-1")
            self.assertEqual(main, attempt / "main.zarr")
            self.assertEqual(remote, server_attempt + "/main.zarr")
            with self.assertRaises(ValueError):
                v.resolve_result(root, "/other/results.zarr", "run-1")
            docs["fullmag-run.json"]["status"] = "failed"
            (attempt / "fullmag-run.json").write_text(json.dumps(docs["fullmag-run.json"]))
            with self.assertRaises(ValueError):
                v.resolve_result(root, "/server/results.zarr", "run-1")

    def test_archive_requires_matching_completed_run_and_history(self):
        members = session_members()
        result = v.inspect_session_archive(archive(members), expected_session="session-1",
                                           expected_run="run-1", expected_profile="archive")
        self.assertEqual(result["scalar_rows"], 2)
        with self.assertRaises(ValueError):
            v.inspect_session_archive(archive(members), expected_run="another-run")
        members["project/current_live_snapshot.json"]["scalar_rows"] = []
        with self.assertRaises(ValueError):
            v.inspect_session_archive(archive(members), expected_profile="archive")
        members["../escape"] = b"bad"
        with self.assertRaises(ValueError):
            v.inspect_session_archive(archive(members))

    def test_historical_archive_checks_pinned_catalogs_and_closure(self):
        members = session_members()
        records = []
        for kind, revision in (("run_catalog", 3), ("artifact_catalog", 4)):
            name = "accepted_provenance/" + kind + ".json"
            data = json.dumps({"revision": revision}).encode()
            members[name] = data
            records.append({"kind": kind, "archive_path": name, "content_sha256": v.sha(data), "byte_count": len(data)})
        provenance = {"accepted_run_id": "run-1", "closure_sha256": "", "records": records, "cas_objects": []}
        digest = v.sha(json.dumps(provenance, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode())
        provenance["closure_sha256"] = "sha256:" + digest
        members["manifest/accepted_provenance.json"] = provenance
        manifest = members["manifest/session.json"]
        manifest.update(format="fullmag.session.v2", profile="solved", accepted_provenance_ref={
            "manifest_ref": "manifest/accepted_provenance.json", "accepted_run_id": "run-1",
            "closure_sha256": "sha256:" + digest})
        snapshot = members["project/current_live_snapshot.json"]
        snapshot.update(scalar_rows=[], metadata={"historical_export": {"project_id": "project-1", "run_id": "run-1"}})
        accepted = {"project_id": "project-1", "run_id": "run-1", "run_catalog_revision": 3, "artifact_catalog_revision": 4}
        self.assertEqual(v.inspect_session_archive(archive(members), expected_run="run-1", accepted=accepted)["scalar_rows"], 0)
        with self.assertRaises(ValueError):
            v.inspect_session_archive(archive(members), accepted={**accepted, "artifact_catalog_revision": 5})

    def test_clock_requires_seventeen_distinct_authored_times(self):
        frames = [{"source_time_s": i * 2e-11} for i in range(17)]
        v.verify_sample_clock(frames)
        frames[-1]["source_time_s"] = frames[-2]["source_time_s"]
        with self.assertRaises(ValueError):
            v.verify_sample_clock(frames)

    def test_scoped_requests_use_explicit_session_path(self):
        scope = v.scope_header({"session_id": "session-1", "session_epoch": "session-1@123",
                                "request_scope_epoch": "instance:2"})
        self.assertEqual(v.scoped_path(v.CURRENT + "/model/scene?x=1", scope),
                         "/sessions/session-1/model/scene?x=1")
        self.assertEqual(v.scoped_path("/sessions", scope), "/sessions")
        with self.assertRaises(ValueError):
            v.scoped_path(v.CURRENT + "/status", "session=bad&epoch=x")

    def test_resume_only_immediately_created_matching_slot(self):
        owner = {"session_id": "baseline"}
        nonce = "a" * 32
        entries = [{"event": "baseline", "session": owner, "project_sha256": "b" * 64},
                   {"event": "planned_output", "server": "/server/project-verify-" + nonce + ".zarr",
                    "local": "/host/project-verify-" + nonce + ".zarr"},
                   {"event": "session_created", "session_id": "session-1"}]
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "journal.jsonl"
            def save():
                path.write_text("".join(json.dumps(e) + "\n" for e in entries))
            save()
            self.assertEqual(v.read_resume_journal(path, "b" * 64, owner)["session_id"], "session-1")
            with self.assertRaises(ValueError):
                v.read_resume_journal(path, "c" * 64, owner)
            entries.append({"event": "solve_intent"})
            save()
            with self.assertRaises(ValueError):
                v.read_resume_journal(path, "b" * 64, owner)

    def test_scope_and_nonfinite_identity_are_rejected(self):
        with self.assertRaises(ValueError):
            v.identity({"session": {"session_id": "s", "session_epoch": "", "request_scope_epoch": "x"}})
        owner = {"session_id": "s", "session_epoch": "e", "request_scope_epoch": "r"}
        class WrongAPI:
            def request(self, path, **kwargs):
                return {"session": {**owner, "session_id": "other"}}
        with self.assertRaises(ValueError):
            v.checked_status(WrongAPI(), owner)


class LiveEvidenceTests(unittest.TestCase):
    owner = {"session_id": "session-1", "session_epoch": "epoch-1", "request_scope_epoch": "scope-1"}
    scope = v.scope_header(owner)
    sub = {"session_epoch": 7}

    def run_resource(self):
        return {"session_id": "session-1", "run_id": "run-1", "status": "completed",
                "requested_backend": "fdm", "requested_device": "cpu",
                "requested_precision": "double", "requested_mode": "strict",
                "resolved_backend": "fdm", "resolved_device": "cpu",
                "resolved_precision": "double", "resolved_mode": "strict"}

    def fake(self, sequences, *, other_command=False, wrong_run=False):
        case = self
        class Fake:
            now = 0.0
            polls = 0
            def clock(self):
                return self.now
            def sleep(self, seconds):
                self.now += seconds
            def request(self, path, **kwargs):
                if path.endswith("/status"):
                    return {"session": case.owner, "solver": {"state": "running"},
                            "run": {"run_id": "run-1"}}
                if path.endswith("/simulation/commands"):
                    commands = [{"command_id": "cmd-1", "kind": "solve", "client_intent_id": "intent",
                                 "status": "completed", "completion_status": "completed"}]
                    if other_command:
                        commands.append({"command_id": "cmd-other"})
                    return {"commands": commands}
                if path.endswith("/simulation/commands/cmd-1"):
                    return {"command_id": "cmd-1", "client_intent_id": "intent", "run_id": "run-1",
                            "execution_binding": {"run_id": "run-1"}}
                if path.endswith("/simulation/runs/current"):
                    return {**case.run_resource(), **({"run_id": "run-other"} if wrong_run else {})}
                if path == v.LIVE:
                    seq = sequences[min(self.polls, len(sequences) - 1)]
                    self.polls += 1
                    return {"session_id": "session-1", "monitors": [
                        {"monitor_id": v.MONITOR, "latest_sequence": seq}]}
                if "/frames/" in path:
                    seq = int(path.rsplit("f", 1)[1])
                    return {"frame_id": f"{v.MONITOR}-f{seq:06d}", "sequence": seq,
                            "session_id": "session-1", "session_epoch": 7, "support": {"object_id": v.OBJECT},
                            "source_step": seq * 200, "source_time_s": seq * 2e-11,
                            "segment_id": 0, "segment_break": False, "q_total": 2.0,
                            "track_samples": [{"track_id": "track-1", "wrapped_m": [seq, 1],
                                               "unwrapped_m": [seq, 1], "q_local": 1.0}]}
                raise AssertionError(path)
        return Fake()

    def collect(self, fake, events):
        return v.collect_live_frames(fake, self.owner, self.scope, self.sub, "cmd-1", "intent", 100,
                                     lambda event, **data: events.append({"event": event, **data}),
                                     clock=fake.clock, sleep=fake.sleep)

    def test_persists_every_frame_with_measurements(self):
        events = []
        frames, run, active = self.collect(self.fake([0, 5, 16]), events)
        self.assertEqual(len(frames), 17)
        self.assertEqual(run["run_id"], "run-1")
        self.assertTrue(active)
        evidence = [e for e in events if e["event"] == "live_frame"]
        self.assertEqual([e["sequence"] for e in evidence], list(range(17)))
        self.assertEqual(evidence[-1]["source_step"], 3200)
        self.assertEqual(evidence[-1]["source_time_s"], 16 * 2e-11)
        self.assertEqual(evidence[-1]["track_samples"][0]["q_local"], 1.0)
        self.assertEqual(evidence[-1]["track_samples"][0]["unwrapped_m"], [16, 1])

    def test_completed_without_progress_retains_partial_evidence(self):
        events = []
        fake = self.fake([0, 2, 2])
        with self.assertRaisesRegex(TimeoutError, "12 seconds"):
            self.collect(fake, events)
        self.assertEqual(len([e for e in events if e["event"] == "live_frame"]), 3)
        self.assertEqual(events[-1]["event"], "partial")
        self.assertTrue(events[-1]["solve_completed"])
        self.assertEqual(events[-1]["live_frames"], 3)
        self.assertLess(fake.now, 13)

    def test_concurrent_command_and_wrong_run_stop_verification(self):
        for fake in (self.fake([0], other_command=True), self.fake([0], wrong_run=True)):
            events = []
            with self.assertRaises(ValueError):
                self.collect(fake, events)
            self.assertEqual(events[-1]["event"], "partial")
            self.assertFalse(any(e["event"] == "live_frame" for e in events))

    def test_requires_strict_double_without_fallback(self):
        v.checked_run(self.run_resource(), self.owner, "run-1")
        for change in ({"resolved_precision": "single"}, {"resolved_mode": "fast"},
                       {"requested_mode": "auto"}, {"resolved_fallback": {"reason": "fallback"}},
                       {"session_id": "other"}, {"run_id": "other"}):
            with self.assertRaises(ValueError):
                v.checked_run({**self.run_resource(), **change}, self.owner, "run-1")

    def test_output_mapping_rejects_linked_ancestor(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "root"
            other = Path(tmp) / "other"
            root.mkdir()
            other.mkdir()
            (root / "magnetic_textures").symlink_to(other, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "Linked WSL"):
                v.mapped_storage(root, "/server", "a" * 32, "/tmp/fullmag")


if __name__ == "__main__":
    unittest.main()
