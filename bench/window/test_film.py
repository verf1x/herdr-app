"""Artificial clips make every fault detectable without a display or wall clock."""
import unittest

import film


class Transitions(unittest.TestCase):
    def setUp(self):
        self.base = list(range(1, 190))
        self.other = [x + 501 for x in self.base]

    def inspect(self, *after, area="feed"):
        series = [self.base, *after]
        times = [(n - 1) * 17 for n in range(len(series))]
        return film.inspect(times, {area: series}, [area])

    def test_blank_side_pane_until_the_next_frame_is_a_blink(self):
        result = self.inspect([0] * len(self.base), self.base, area="right")
        self.assertEqual(result["issues"], [dict(kind="BLINK", pane="right", frame=1, ms=0)])

    def test_a_transient_substitution_is_a_flash(self):
        result = self.inspect(self.other, self.other, self.base, area="list")
        self.assertEqual(result["issues"], [dict(kind="FLASH", pane="list", frame=1, ms=0)])

    def test_backtracking_motion_is_distinct_from_a_long_scroll(self):
        a, b, c = (self.base[dy:] + [0] * dy for dy in [16, 32, 48])
        moves = self.inspect(a, b, c)
        self.assertEqual(moves["issues"], [])
        self.assertEqual([x["dy"] for x in moves["motion"]], [-16] * 3)
        back = self.inspect(a, b, a)
        self.assertIn(dict(kind="JERK", pane="feed", frame=3, ms=34, dy=16), back["issues"])

    def test_static_rows_and_a_real_navigation_are_not_a_successful_scroll(self):
        self.assertFalse(self.inspect(self.base, self.base)["changes"])
        self.assertFalse(self.inspect(self.other, self.other)["motion"])
        result = self.inspect([0] * len(self.base), [0] * len(self.base))
        self.assertFalse(result["issues"])

    def test_switch_needs_a_changed_feed_but_not_vertical_motion(self):
        switch = self.inspect(self.other, self.other)
        self.assertTrue(film.passes_check(switch, "switch"))
        self.assertFalse(film.passes_check(switch, "scroll"))
        self.assertFalse(film.passes_check(self.inspect(self.other, self.other, area="list"), "switch"))
        self.assertFalse(film.passes_check(self.inspect(self.other, self.base), "switch"))

    def test_side_pane_changes_do_not_count_as_feed_motion(self):
        result = film.inspect(
            [-17, 0, 17],
            {"feed": [self.base, self.base, self.base],
             "list": [self.base, self.other, self.base]},
            ["feed", "list"],
        )
        self.assertTrue(result["changes"])
        self.assertFalse(result["motion"])

    def test_feed_change_without_scroll_does_not_pass_check(self):
        result = self.inspect(self.other, self.other)
        self.assertTrue(result["changes"])
        self.assertFalse(result["motion"])
        self.assertFalse(film.passes_check(result))

    def test_no_match_is_invented_for_a_repeated_line(self):
        self.assertEqual(film.scroll([1, 2, 3] * 40, [2, 3, 1] * 40), 0)

    def test_loss_of_contrast_in_actual_pixel_rows_is_detected_in_both_themes(self):
        for background in (20, 248):
            blank = bytes([background]) * (film.WIDTH * film.HEIGHT)
            busy = bytearray(blank)
            for y in range(film.TOP, film.TOP + 120):
                offset = y * film.WIDTH + 550
                busy[offset:offset + 35] = bytes([255 - background]) * 35
            a, b = [film.rows(data, *film.PANES["feed"]) for data in [busy, blank]]
            result = film.inspect([-15, 2, 18], {"feed": [a, b, a]}, ["feed"])
            self.assertEqual(result["issues"][0]["kind"], "BLINK")

    def test_the_input_cannot_fall_outside_the_clip(self):
        with self.assertRaises(ValueError):
            film.inspect([2, 18, 30], {})

    def test_an_empty_recording_cannot_pass_the_regression_proof(self):
        film.check_regressions([-12, 4], {"feed": [self.base]})
        with self.assertRaises(RuntimeError):
            film.check_regressions([-12, 4], {"feed": [[0] * 200]})


if __name__ == "__main__":
    unittest.main()
