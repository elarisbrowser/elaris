# SPDX-License-Identifier: GPL-3.0-only

import unittest

from pacing import analyze, check_paced


class PacingTests(unittest.TestCase):
    def setUp(self):
        self.inputs = [i / 120 for i in range(120)]
        self.motion = [i / 60 for i in range(60)]

    def check(self):
        report = analyze(self.motion, self.inputs, [])
        return check_paced(report, self.motion, self.inputs, 2, 50)

    def test_regular_motion(self):
        self.assertIsNone(self.check())

    def test_missing_input_invalidates_trial(self):
        del self.inputs[15:20]
        self.assertIn("Invalid trial", self.check())

    def test_stopped_motion(self):
        del self.motion[-6:]
        self.assertIn("cover", self.check())

    def test_repeated_holds(self):
        del self.motion[30]
        del self.motion[10]
        self.assertIn("rate", self.check())

    def test_single_stall_with_local_frame_context(self):
        self.motion = [i / 60 for i in range(120)]
        self.inputs = [i / 120 for i in range(240)]
        del self.motion[30:35]
        frames = [{"t": 100_000_000}, {"t": 500_000_000, "total": 10_000}]
        report = analyze(self.motion, self.inputs, frames)
        gap, = report["long_intervals"]
        self.assertAlmostEqual(gap["gap_ms"], 100)
        self.assertEqual([f["t"] for f in gap["frames"]], [500_000_000])
        self.assertIn("Worst", self.check())


if __name__ == "__main__":
    unittest.main()
