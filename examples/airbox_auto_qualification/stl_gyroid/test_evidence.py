import unittest
from unittest.mock import patch

import evidence


class ProbeEvidenceTest(unittest.TestCase):
    def test_published_baseline(self):
        baseline = evidence.summarize("volume-raw-selected")
        self.assertEqual(baseline, evidence.read("evidence.json")["volume-raw-selected"])

    def test_changed_chord_with_stale_pass_is_rejected(self):
        name = "gyroid-47.volume-raw-selected.checks.json"
        report = evidence.read(name)
        row = next(
            r for r in report["raw"]
            if r["core"] and r["series"] == "validation"
            and r["kind"] == "ferromagnet" and r["pass"]
        )
        row["maximum_chord_m"] = 1e-6
        read = evidence.read
        with patch.object(evidence, "read", side_effect=lambda path: report if path == name else read(path)):
            with self.assertRaisesRegex(ValueError, "Inconsistent maximum chord"):
                evidence.summarize("volume-raw-selected")

    def test_changed_pass_flag_is_rejected(self):
        reference = {"source": 1, "start_m": [0., 0., 0.], "end_m": [3e-9, 0., 0.], "target_m": 1e-9}
        row = {"source": 1, "start_m": reference["start_m"], "end_m": reference["end_m"],
               "target_element_size_m": 1e-9, "maximum_chord_m": 1.5e-9,
               "maximum_normalized_chord": 1.5, "distinct_tetrahedra": 3, "pass": True}
        with self.assertRaisesRegex(ValueError, "Inconsistent pass flag"):
            evidence.passed_probe(row, reference, 3)


if __name__ == "__main__":
    unittest.main()
