"""One test process may itself run a Rust test in a child process."""

import unittest

from run_rkky_qualification import single_target_summary


class SummaryTests(unittest.TestCase):
    def test_only_outer_harness_is_counted(self):
        child = "test result: ok. 1 passed; 0 failed; 0 ignored;"
        self.assertEqual(single_target_summary(child + "\n" + child), (1, 0, 0))
        self.assertEqual(
            single_target_summary(child + "\ntest result: ok. 12 passed; 0 failed; 0 ignored;"),
            (12, 0, 0),
        )

    def test_failures_and_ignored_tests_reject_a_group(self):
        good = "test result: ok. 1 passed; 0 failed; 0 ignored;"
        for bad in ["test result: FAILED.", "test result: ok. 2 passed; 0 failed; 1 ignored;"]:
            with self.assertRaises(RuntimeError):
                single_target_summary(bad + "\n" + good)
        with self.assertRaises(RuntimeError):
            single_target_summary("no test was run")
