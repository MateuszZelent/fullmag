from __future__ import annotations

import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


REPO_ROOT = Path(__file__).resolve().parents[1]
MANIFEST_PATH = REPO_ROOT / "docs/specs/mtj-authoring-parameter-parity-v1.json"

REQUIRED_FAMILIES = {
    "interlayer_exchange",
    "exchange_bias",
    "interfacial_anisotropy",
    "voronoi_granular",
    "tunnel_barrier",
    "external_circuit",
    "mtj_sweeps",
}


class MtjAuthoringParameterParityManifestTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))

    def test_manifest_schema_families_and_unique_parameter_ids(self) -> None:
        self.assertEqual(
            self.manifest.get("schema_version"),
            "mtj_authoring_parameter_parity.v1",
        )
        families = self.manifest.get("families")
        self.assertIsInstance(families, list)
        self.assertEqual(set(families), REQUIRED_FAMILIES)

        parameters = self.manifest.get("parameters")
        self.assertIsInstance(parameters, list)
        self.assertGreaterEqual(len(parameters), 25)

        seen_ids: set[str] = set()
        seen_families: set[str] = set()
        for entry in parameters:
            self.assertIsInstance(entry, dict)
            for key in (
                "id",
                "family",
                "variant",
                "python_path",
                "ir_path",
                "ui_field",
                "unit",
                "kind",
                "status",
                "round_trip",
                "planner_error_class",
            ):
                self.assertIn(key, entry)
                self.assertIsInstance(entry[key], str)
                self.assertTrue(entry[key], f"empty {key} in {entry}")
            self.assertNotEqual(entry["status"], "validated")
            self.assertNotIn(entry["id"], seen_ids, f"duplicate parameter id {entry['id']}")
            seen_ids.add(entry["id"])
            seen_families.add(entry["family"])
            self.assertIn(entry["family"], REQUIRED_FAMILIES)
        self.assertEqual(seen_families, REQUIRED_FAMILIES)

    def test_unsupported_cases_forbid_silent_fallback(self) -> None:
        cases = self.manifest.get("unsupported_cases")
        self.assertIsInstance(cases, list)
        self.assertGreaterEqual(len(cases), 4)
        for case in cases:
            self.assertTrue(case.get("id"))
            self.assertTrue(case.get("request"))
            self.assertTrue(case.get("error_class"))
            self.assertIs(case.get("fallback_forbidden"), True)

    def test_allow_ci_cargo_requires_github_actions_environment(self) -> None:
        from scripts import verify_mtj_authoring_parameter_parity as parity

        with tempfile.TemporaryDirectory() as tmpdir:
            report_path = Path(tmpdir) / "report.json"
            with patch.dict(os.environ, {}, clear=True):
                with self.assertRaisesRegex(ValueError, "Refusing to invoke host cargo"):
                    parity.run_gate(
                        report_path,
                        skip_rust=False,
                        skip_ui=True,
                        allow_ci_cargo=True,
                    )

            with patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}, clear=True):
                with patch.object(
                    parity,
                    "_run",
                    side_effect=lambda label, command, **kwargs: {
                        "label": label,
                        "status": "pass",
                        "exit_code": 0,
                        "command": " ".join(command),
                        "output_tail": "",
                    },
                ) as run_mock:
                    report = parity.run_gate(
                        report_path,
                        skip_rust=False,
                        skip_ui=True,
                        allow_ci_cargo=True,
                    )
                self.assertEqual(report["status"], "pass")
                rust_cmds = [
                    call.args[1]
                    for call in run_mock.call_args_list
                    if call.args[0] == "rust"
                ]
                self.assertEqual(
                    rust_cmds,
                    [
                        ["cargo", "test", "--locked", "--lib", "-p", "fullmag-authoring", "mtj"],
                        ["cargo", "test", "--locked", "--lib", "-p", "fullmag-api", "mtj_authoring"],
                    ],
                )


if __name__ == "__main__":
    unittest.main()
