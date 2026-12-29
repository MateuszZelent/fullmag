"""Regression tests for qualified Study identity and resolved FDM regions."""

import unittest
from types import SimpleNamespace

from fullmag.analysis.textures.sources import _snapshot_identity
from fullmag.analysis.textures.worker import _source_options


class StudyTextureIdentityTests(unittest.TestCase):
    def test_identity_preserves_study_owner(self):
        support = SimpleNamespace(object_id="film", plane="xy", layer_index=0,
                                  slice_coordinate_m=None, space_fingerprint=lambda: "space")
        identity = dict(project_id="p", run_id="run-a", task_id="task", step_id="drive",
                        case_id="case-a", attempt_id="attempt-a", ownership_epoch=3,
                        artifact_id="artifact-a", artifact_sha256="a" * 64)
        snapshot = {"stage_id": "drive", "study_result_identity": identity}
        source = _snapshot_identity(snapshot, support)
        self.assertEqual(source.source_kind, "saved_study")
        self.assertEqual(source.attempt_id, "attempt-a")
        self.assertEqual(source.dataset_id, "artifact-a")
        changed = _snapshot_identity({**snapshot, "study_result_identity":
                                      {**identity, "attempt_id": "attempt-b"}}, support)
        self.assertNotEqual(source.content_hash, changed.content_hash)
        with self.assertRaisesRegex(ValueError, "stage identity"):
            _snapshot_identity({**snapshot, "stage_id": "relax"}, support)

    def test_published_snapshot_reports_missing_history(self):
        from fullmag.analysis.textures.worker import execute_texture_analysis_job
        identity = dict(project_id="p", run_id="run-a", task_id="task", step_id="drive",
                        case_id="case-a", attempt_id="attempt-a", ownership_epoch=3,
                        artifact_id="artifact-a", artifact_sha256="a" * 64)
        snapshot = dict(kind="active_session_snapshot", grid=dict(nx=8, ny=8, nz=1),
                        cell_size_m=[1e-9, 1e-9, 1e-9], origin_m=[0., 0., 0.],
                        periodic_axes=[False, False], object_id="film", object_is_full_grid=True,
                        plane="xy", layer=0, time_s=1e-12, time_kind="physical_s",
                        latest_magnetization=[[0., 0., 1.]] * 64, stage_id="drive",
                        study_result_identity=identity)
        result = execute_texture_analysis_job(dict(operation="track", inline_payload=snapshot,
                                                   stage_id="drive", object_id="film",
                                                   support=dict(plane="xy")))
        self.assertEqual(result["recorded_sample_count"], 1)
        self.assertTrue(any("trajectory history is unavailable" in w for w in result["warnings"]))
        self.assertEqual(result["manifest"]["source"]["source_kind"], "saved_study")

    def test_only_resolved_matching_fdm_region_is_accepted(self):
        spec = {"support": {"region_id": "rim"}}
        snapshot = {"kind": "active_session_snapshot", "region_id": "rim", "active_mask": [True]}
        _source_options(spec, snapshot)
        for changed in ({**snapshot, "region_id": "other"},
                        {**snapshot, "active_mask": None},
                        {**snapshot, "kind": "active_fem_snapshot"}):
            with self.assertRaisesRegex(ValueError, "unsupported_support"):
                _source_options(spec, changed)
        with self.assertRaisesRegex(ValueError, "unsupported_support"):
            _source_options({"support": {"mask_id": "rim"}}, snapshot)


if __name__ == "__main__":
    unittest.main()
