import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import speed


class Measurements(unittest.TestCase):
    def test_ocr_returns_document_text(self):
        completed = type("Completed", (), {"stdout": "Order 1999\\n"})()
        with patch.object(speed.subprocess, "run", return_value=completed) as run:
            text = speed.ocr(Path("README.png"))
            self.assertTrue(speed.has_readme_marker(text))
            self.assertFalse(speed.has_readme_marker("cart.rs"))
            self.assertEqual(text, "order 1999\\n")
        run.assert_called_once()

    def test_only_the_journal_counts_towards_the_profile(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            state = root / "state"
            (state / "bin").mkdir(parents=True)
            engine = root / "engine"
            engine.write_bytes(bytes(10240))
            for tool in ("kit", "open", "code", "cursor"):
                (state / "bin" / tool).symlink_to(engine)
            journal = state / "journal.db"
            journal.write_bytes(b"hello")
            os.link(journal, state / "another_name")
            self.assertEqual(speed.storage(state), dict(logical_bytes=5,
                             allocated_bytes=journal.stat().st_blocks * 512))

    def test_short_lived_agents_never_inherit_cpu_time_from_the_previous_pid(self):
        sample = {(1, 200): ("window", 0, 300), (2, 400): ("engine", 11, 100),
                  (3, 300): ("agents", 547, 22)}
        after = dict(sample)
        del after[3, 300]
        after[3, 900] = ("agents", os.sysconf("SC_CLK_TCK"), 43)
        used = speed.usage(sample, after, 5)
        self.assertEqual(used["agents"]["cpu_percent"], 20.0)
        self.assertEqual(used["agents"]["pss_kib"], 43)
        self.assertEqual(used["window"]["cpu_percent"], 0)

    def test_finished_processes_are_not_reported_as_idle(self):
        after = {(1, 200): ("window", 0, 300), (2, 400): ("engine", 11, 100)}
        before = {**after, (3, 300): ("agents", 547, 22)}
        used = speed.usage(before, after, 5)
        self.assertNotIn("agents", used)
        self.assertEqual(speed.exited(before, after), {"agents": 1})
        self.assertEqual(speed.exited(before, {**after, (3, 301): ("agents", 4, 8)}), {"agents": 1})
        self.assertEqual(speed.exited(before, before), {})

    def test_an_engine_that_disappears_cannot_look_free(self):
        with self.assertRaises(RuntimeError):
            speed.usage({}, {(5, 0): ("window", 1, 300)}, 5)


if __name__ == "__main__":
    unittest.main()
