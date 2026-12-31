"""Integrity checks for the paired T15 reducer."""
import copy
import unittest

from podman_storage_performance import compare, parse, summarize


def observation(pair, mode):
    return dict(case="agents", pair=str(pair), mode=mode, scans=str(int(mode == "gc")),
                work="3", elapsed_ns="1000000", overlap_ns="300000")


class StoragePairsTests(unittest.TestCase):
    def setUp(self):
        self.rows = [observation(i, mode) for i in range(-4, 30) for mode in ("base", "gc")]

    def test_bad_arm_work_or_overlap_rejects_the_series(self):
        for override in (dict(mode="base"), dict(scans="0"), dict(work="2"),
                         dict(overlap_ns="0"), dict(pair="31"), dict(elapsed_ns="0")):
            with self.subTest(override=override), self.assertRaises(ValueError):
                parse([*self.rows[:-1], {**self.rows[-1], **override}])
        with self.assertRaises(ValueError):
            parse(self.rows[2:])

    def test_excludes_only_warmup_and_preserves_a_measurable_slowdown(self):
        rows = copy.deepcopy(self.rows)
        for row in rows:
            if row["mode"] == "gc":
                row["elapsed_ns"] = "500000" if int(row["pair"]) < 0 else "2000000"
        result = summarize(parse(rows))["agents"]
        self.assertEqual(result["pairs"], 30)
        self.assertEqual(result["elapsed_ms"], [1, 2, 2, 2, 2])
        self.assertEqual(result["work_per_second"], [3000, 1500, .5, .5, .5])

    def test_requests_keep_their_paired_blocks(self):
        data = [([1, 1, 10], [2, 2, 20]), ([3, 5, 6], [6, 10, 12])]
        self.assertEqual(compare(data, percentile=.95, draws=100), [9, 18, 2, 2, 2])

    def test_invalid_errors_and_missing_api_observations_are_rejected(self):
        for changes in (dict(case="hmr", work=1, api_ns="20", confirm_ns="1000000"),
                        dict(case="fem_relax_gpu_smoke", work=4, max_abs_error="nan")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                parse([{**row, **changes} for row in self.rows])
