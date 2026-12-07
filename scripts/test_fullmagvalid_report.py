import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "ci"))
import fullmagvalid_report as fmv_rep  # noqa: E402


class FullMagValidReportTests(unittest.TestCase):
    def test_parses_python_unittest_and_node_tap_cases(self) -> None:
        sample = "\n".join(
            [
                "test_root_resolution (test_fullmag_storage.StorageTests) ... ok",
                "test_broken_path (test_fullmag_storage.StorageTests) ... FAIL",
                "test_optional (test_fullmag_storage.StorageTests) ... skipped 'win only'",
                "ok 1 - cleans control-room next dir safely",
                "not ok 2 - rejects traversal outside checkout",
            ]
        )
        cases = fmv_rep.parse_test_cases(sample, fallback_suite="node_guard")
        self.assertEqual(len(cases), 5)
        self.assertEqual(cases[0]["name"], "test_root_resolution")
        self.assertEqual(cases[0]["status"], "passed")
        self.assertEqual(cases[1]["status"], "failed")
        self.assertEqual(cases[2]["status"], "skipped")
        self.assertEqual(cases[3]["name"], "cleans control-room next dir safely")
        self.assertEqual(cases[3]["status"], "passed")
        self.assertEqual(cases[4]["status"], "failed")

    def test_builds_v1_report_with_github_actions_attempt_and_pr_metadata(self) -> None:
        env = {
            "GITHUB_ACTIONS": "true",
            "GITHUB_REPOSITORY": "MateuszZelent/fullmag",
            "GITHUB_SERVER_URL": "https://github.com",
            "GITHUB_RUN_ID": "987654",
            "GITHUB_RUN_ATTEMPT": "2",
            "GITHUB_JOB": "storage-guards",
            "GITHUB_WORKFLOW": "contract-guard",
            "GITHUB_HEAD_REF": "antigravity/fullmagvalid-v2",
            "GITHUB_REF": "refs/pull/42/merge",
            "GITHUB_ACTOR": "MateuszZelent",
            "RUNNER_OS": "Linux",
            "RUNNER_NAME": "GitHub Actions 7",
        }
        report = fmv_rep.build_report(
            scenario_id="contract-guard-storage",
            commit_sha="A" * 40,
            verdict="passed",
            cases=[{"name": "test_a", "suite_name": "s", "status": "passed", "duration_ms": 5, "message": None}],
            duration_ms=420,
            started_at="2026-12-07T12:00:00Z",
            finished_at="2026-12-07T12:00:01Z",
            env=env,
        )
        self.assertEqual(report["schema_version"], "fullmagvalid/ci-report-v1")
        self.assertEqual(report["commit_sha"], "a" * 40)
        self.assertEqual(report["external_run_id"], "987654")
        self.assertEqual(report["external_run_attempt"], 2)
        self.assertEqual(report["external_pr_number"], 42)
        self.assertEqual(report["ref_name"], "antigravity/fullmagvalid-v2")
        self.assertEqual(report["environment_id"], "env-github-ubuntu")
        self.assertEqual(
            report["external_job_url"],
            "https://github.com/MateuszZelent/fullmag/actions/runs/987654/attempts/2",
        )

    def test_cli_runs_command_and_writes_json_report(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            out_file = Path(tmp) / "report.json"
            rc = fmv_rep.main(
                [
                    "--scenario-id",
                    "contract-guard-storage",
                    "--output",
                    str(out_file),
                    "--commit-sha",
                    "b" * 40,
                    "--cmd",
                    f"{sys.executable} -c \"print('test_ok (suite.T) ... ok')\"",
                ]
            )
            self.assertEqual(rc, 0)
            payload = json.loads(out_file.read_text(encoding="utf-8"))
            self.assertEqual(payload["verdict"], "passed")
            self.assertEqual(payload["commit_sha"], "b" * 40)
            self.assertEqual(len(payload["cases"]), 1)
            self.assertEqual(payload["cases"][0]["name"], "test_ok")


if __name__ == "__main__":
    unittest.main()
