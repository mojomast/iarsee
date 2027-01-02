"""Pure fixtures only: no GPUI process, window access, OCR or capture."""
import os
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import rooms_walkthrough as walk
else:
    import rooms_walkthrough as walk


def words(text):
    return [(word, 0, 0) for word in text.split()]


class WalkthroughTests(unittest.TestCase):
    def setUp(self):
        self.home = words("private lan room create room join room") + [
            ("group", 340, 250), ("rooms", 387, 250), ("mailbox", 472, 251)]

    def test_distinct_verified_controls(self):
        for target, point in (("group", (340, 250)), ("mailbox", (472, 251))):
            self.assertEqual(walk.button(self.home, (1080, 720), target), point)

    def test_never_guess_changed_controls(self):
        for sample in ([], self.home[:-1], self.home + [("group", 99, 22)],
                       self.home[:-1] + [("mailbox", 472, 355)],
                       self.home[:-1] + [("mailbox", 355, 251)]):
            with self.assertRaises(walk.Blocked):
                walk.button(sample, (1080, 720), "mailbox")

    def test_distinct_prerequisites_only(self):
        for panel, notice in (
            ("mailbox", "protected mailbox finish saving or restoring the original device first"),
            ("group", "group rooms group host unavailable independent checkpoint review"),
        ):
            walk.require(words(notice), walk.PANELS[panel])
            with self.assertRaises(walk.Blocked):
                walk.require(self.home, walk.PANELS[panel])
            with self.assertRaises(walk.Blocked) as error:
                walk.require(words("sensitive synthetic marker"), walk.PANELS[panel])
            self.assertEqual(str(error.exception), "unexpected-panel")

    def test_profile_allowlist(self):
        with patch.dict(os.environ, {"IARSEE_DATA_DIR": "old", "USERPROFILE": "old",
                                     "IARSEE_TEST_OUTBOX_VAULT": "1", "TOKEN": "old"}, clear=True):
            env = walk.environment(Path("fixture"))
        self.assertNotIn("old", env.values())
        self.assertNotIn("TOKEN", env)
        self.assertNotIn("IARSEE_TEST_OUTBOX_VAULT", env)
        for name in ("IARSEE_DATA_DIR", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "TEMP", "TMP"):
            self.assertEqual(env[name], "fixture")

    def test_owned_window_only(self):
        process, gui, api = Mock(pid=7), Mock(), Mock()
        process.poll.return_value = None
        gui.GetWindowText.return_value = "iarsee fixture"
        gui.GetForegroundWindow.return_value = 55
        api.GetWindowThreadProcessId.return_value = (9, 7)

        def check():
            walk.owned(process, 42, 9, "private", gui, api, lambda _: "private")

        check()
        for method, value in (
            (process.poll, 0), (gui.IsWindow, False), (gui.IsWindowVisible, False),
            (gui.GetWindowText, "other"), (gui.GetForegroundWindow, 42),
            (api.GetWindowThreadProcessId, (9, 77)), (api.GetWindowThreadProcessId, (8, 7)),
        ):
            previous = method.return_value
            method.return_value = value
            with self.assertRaises(walk.Blocked):
                check()
            method.return_value = previous
        with self.assertRaises(walk.Blocked):
            walk.owned(process, 42, 9, "private", gui, api, lambda _: "other")

    def test_bad_provenance_stops_before_supervisor(self):
        with patch.object(walk, "supervise") as start, patch.object(
            walk.sys, "argv", ["walk", "iarsee.exe", "--sha256", "abc", "--source", "5e84867"]
        ), self.assertRaises(walk.Blocked):
            walk.main()
        start.assert_not_called()


if __name__ == "__main__":
    unittest.main()
