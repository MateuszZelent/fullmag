import unittest

from scripts.analysis.measure_magnetic_overlay_latency import correlate, distribution


class OverlayLatencyTests(unittest.TestCase):
    def setUp(self):
        same = dict(session_id="test", session_epoch=12, monitor_id="cores")
        self.sub = dict(same, object_id="plane")
        self.frame = dict(same, support={"object_id": "plane"}, sequence=0, source_step=5,
                          source_time_s=2e-12, time_kind="physical_time", segment_break=False,
                          track_samples=[{}, {}], handoff_unix_ms=1000, published_at_unix_ms=1070)
        self.journal = [{"run_id": "r", "subscription": self.sub},
                        {"frame": self.frame, "status": {"run_id": "r"}}]
        self.view = dict(overlay_id="live:cores:cores-f000004", step=5, time_s=2e-12,
                         marker_count=2, visible=True, handoff_unix_ms=1000,
                         published_at_unix_ms=1110, dom_received_unix_ms=1190, presented_unix_ms=1232)
        self.presentations = [self.view]
        self.receipt = dict(state="passed", attempt="a", observation={
            "run_id": "r", "session_unchanged": True, "object_id": "plane",
            "live_timing": {"presentations": self.presentations}})

    def test_browser_subscription_has_its_own_publication_time(self):
        self.presentations.append(self.view.copy())
        report = correlate(self.receipt, self.journal)
        self.assertEqual(len(report["samples"]), 1)
        self.assertEqual(report["samples"][0]["handoff_to_publication_ms"], 110)
        self.assertEqual(report["samples"][0]["publication_to_dom_ms"], 80)
        self.assertEqual(report["samples"][0]["dom_to_presentation_ms"], 42)
        self.assertEqual(report["distributions_ms"]["handoff_to_presentation_ms"]["p95"], 232)
        self.assertEqual(report["excluded"][0][1], "repeated_overlay")
        self.assertEqual(distribution(range(1, 21))["p95"], 19)

    def test_rejects_mixed_handoffs_monitor_and_run(self):
        for record, key, value in [(self.view, "handoff_unix_ms", 900), (self.view, "step", 8),
                                   (self.view, "marker_count", 1), (self.view, "overlay_id", "live:y:z"),
                                   (self.journal[0], "run_id", "old"), (self.frame, "segment_break", True)]:
            old = record[key]
            record[key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                correlate(self.receipt, self.journal)
            record[key] = old

    def test_no_invented_times_for_hidden_expired_or_reversed_frames(self):
        for field, value in [("visible", False), ("published_at_unix_ms", None),
                             ("time_s", None), ("dom_received_unix_ms", 1109)]:
            self.presentations[0] = dict(self.view, **{field: value})
            with self.subTest(field=field):
                report = correlate(self.receipt, self.journal)
                self.assertEqual(len(report["excluded"]), 1)
                self.assertIsNone(report["distributions_ms"]["handoff_to_presentation_ms"])


if __name__ == "__main__":
    unittest.main()
