"""Pure fixtures only: no GPUI process, window access, OCR or capture."""
import os
import sys
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import rooms_walkthrough as walk
else:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import rooms_walkthrough as walk


def words(text):
    return [(word, 0, 0) for word in text.split()]


def row(text, y, x=300):
    return [(word, x + 52 * i, y) for i, word in enumerate(text.split())]


def summary(name):
    return (row("group rooms", 100) + row("local draft only", 130)
            + row("plan a private group", 170) + row("name " + name, 200)
            + row("description none", 230) + row("no later invitations", 260)
            + row("workspace", 290) + row("device", 370)
            + row("group name next workspace", 460))


class NavigationTests(unittest.TestCase):
    def test_magnified_row_requires_both_labels(self):
        image = Mock(size=(1484, 925))
        home = row("private lan room", 262) + row("group _ _", 489, 431)
        strip = [("group", 151, 76), ("rooms", 284, 75), ("mailbox", 544, 71)]
        with patch.object(walk, "recognize", side_effect=[home, strip, home, strip[:2]]):
            self.assertEqual(walk.home_button(image, None, "mailbox"), (562, 487))
            with self.assertRaises(walk.Blocked):
                walk.home_button(image, None, "group")


class DraftTests(unittest.TestCase):
    def setUp(self):
        self.image = Mock(size=(1080, 720))
        self.start = (words("group rooms group host unavailable checkpoint review")
                      + row("set up private group", 300))
        self.editor = (row("local draft only", 130) + row("group name _ bytes", 170)
                       + row("choose edit field", 260)
                       + row("keep text edit field cancel edit", 300))
        self.blank = summary("choose a name")
        self.typed = self.editor + row("cedar club", 210)
        self.click = Mock(side_effect=[10, 30, 50, 70])
        self.type_name = Mock()
        self.retain = Mock()

    def exercise(self, *screens):
        observe = Mock(side_effect=[(self.image, screen, 20 * i)
                                    for i, screen in enumerate(screens, 1)])
        walk.draft_walk(self.image, self.start, self.click, observe, self.type_name, self.retain)

    def test_verified_draft_then_named_summary_only(self):
        self.exercise(self.blank, self.editor, self.typed, summary("cedar club"))
        self.assertEqual([c.args[1] for c in self.click.call_args_list],
                         [(300, 300), (300, 460), (404, 300), (300, 300)])
        self.type_name.assert_called_once_with()
        self.assertEqual([c.args[0] for c in self.retain.call_args_list],
                         ["group-draft", "group-named"])
        for call in self.image.crop.call_args_list:
            self.assertEqual(call.args[0], (0, 0, 1080, 275))
        self.assertEqual(self.retain.call_args.args[2:], ("named-local-draft", 30, 80))

    def test_ambiguous_setup_never_activates(self):
        self.start.extend(row("set up private group", 420))
        with self.assertRaises(walk.Blocked):
            self.exercise()
        self.click.assert_not_called()

    def test_missing_edit_button_cannot_use_instruction(self):
        with self.assertRaises(walk.Blocked):
            self.exercise(self.blank, [w for w in self.editor if w != ("field", 456, 300)])
        self.type_name.assert_not_called()
        self.retain.assert_called_once()

    def test_wrong_editor_or_incomplete_name_stops_before_keep(self):
        with self.assertRaises(walk.Blocked):
            self.exercise(self.blank, self.editor, self.editor + row("cedar", 210))
        self.assertEqual(self.click.call_count, 3)
        self.retain.assert_called_once()

    def test_editor_text_is_not_named_summary_evidence(self):
        with self.assertRaises(walk.Blocked):
            self.exercise(self.blank, self.editor, self.typed, self.typed)
        self.retain.assert_called_once()

    def test_invalid_crop_or_name_never_saved(self):
        for sample in (summary("other"), summary("cedar club") + row("description none", 500),
                       summary("cedar club")[:-9] + row("no later invitations", 150)):
            with self.assertRaises(walk.Blocked):
                walk.draft_crop(sample, self.image.size, "cedar club")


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
