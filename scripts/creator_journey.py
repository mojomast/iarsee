"""Opt-in 125% Windows visual regression. Called only inside windows_preview's private job."""
from hashlib import sha256
import time

import win32con as wc
import win32gui


def exercise(hwnd, tool, image, post, snapshot):
    # Coordinates are relative to a crop of the 1493 x 934 Lab window.
    # Require the reviewed text and background of each individual control.
    # An unknown DPI, theme or changed button must stop the run before input.
    def verify(box, expected):
        if image.size != (1493, 934):
            raise RuntimeError(f"Uncalibrated window size: {image.size}")
        rect = tuple(p + offset for p, offset in zip(box, (312, 53, 312, 53)))
        actual = sha256(image.crop(rect).convert("RGB").tobytes()).hexdigest()[:24]
        if actual != expected:
            raise RuntimeError(f"Unexpected {tool} pixels in {box}; inspect the last frame")

    def click(stage, x, y, width, expected):
        nonlocal image
        verify((x - width, y - 10, x + width, y + 10), expected)
        left, top, _, _ = win32gui.GetWindowRect(hwnd)
        a, b = win32gui.ScreenToClient(hwnd, (left + 312 + x, top + 53 + y))
        point = a | (b << 16)
        # The parent callback checks desktop, PID and nonactivation on every message.
        post(wc.WM_MOUSEMOVE, 0, point)
        time.sleep(.17)
        post(wc.WM_LBUTTONDOWN, wc.MK_LBUTTON, point)
        time.sleep(.09)
        post(wc.WM_LBUTTONUP, 0, point)
        image = snapshot(f"{tool}-{stage}", .5)

    if tool == "appstudio":
        click("review", 112, 277, 50, "5bda1074001b1608b43101fc")
        click("accept", 150, 458, 50, "e853c8ced7ef987a4b31c0e1")
        click("draft", 83, 404, 16, "8916fff40cbdfc64c510b8a0")
        click("run", 54, 206, 15, "293644fb4bd56ca9c9cce053")
        votes = (40, 566, 220, 591)
        verify(votes, "0bbafdaadfe89f88b49579bd")  # Art 0, Science 0
        click("alice", 654, 502, 43, "78e2c0b125ce2ae6b928ec3c")
        verify(votes, "ff4be4b44a2fe69408eb3438")  # 1, 0
        click("bob", 767, 540, 43, "b7cf66d2fd42316363e7f79a")
        verify(votes, "e706e788e96fbf431f724e5d")  # 1, 1
        click("revote", 652, 541, 43, "ff803fff276f262bebaf3b51")
        verify(votes, "71228889cc37fbe189b2490b")  # 0, 2
        click("increment", 162, 411, 32, "b1a3ad1a5120a8b5be5d9508")
        click("save", 322, 207, 27, "0be815a555fe278395791d4a")
        verify((39, 519, 131, 539), "3f361673aeb51990126af86a")
        for char in "Science Club":
            post(wc.WM_CHAR, ord(char))
        image = snapshot("appstudio-named", .5)
        click("saved", 85, 529, 46, "3f361673aeb51990126af86a")
        verify((32, 235, 260, 258), "4be738a24b141ccc32e22f1f")  # in-memory name
        verify((40, 600, 220, 625), "71228889cc37fbe189b2490b")
        verify((40, 434, 120, 456), "981dca6a53de5d0adfe725e1")  # counter 1
    elif tool == "workspaces":
        click("creative", 241, 198, 50, "c4df6831543239bcda425aa8")
        click("copy", 99, 256, 50, "b6993c3c5a1fecaf86c21b90")
        click("reorder", 723, 474, 16, "a352117988d89c5a517f0a0c")
        click("terminal", 350, 324, 15, "447037f0a3fc1c8f00a81b2f")
        verify((30, 212, 240, 244), "424f56bdffd3215048f2ef4f")  # revision 3
        verify((40, 379, 207, 410), "6bf0ecf38c4379c59ea25e45")  # board first
        decision = (30, 733, 219, 755)
        for stage in ("enable", "reenable"):
            verify(decision, "0d79d58b230d7056ea8ac0cf")
            click(stage, 690, 744, 45, "f507a6595bd9656d1957717d")
            verify(decision, "9f41a5f565253b2c5f63600e")
            if stage == "enable":
                click("reset", 799, 744, 21, "9afb3433d7c8fbda7e5c7a4e")
        click("duplicate", 76, 269, 34, "49eb934390a4092fad61f1e9")
        verify((30, 250, 240, 277), "c62423a06e97850f527b454f")  # copy 2, revision 1
        verify((307, 335, 396, 375), "e56d64e269831d6cc76596dd")  # Terminal
        verify((40, 411, 207, 442), "6bf0ecf38c4379c59ea25e45")  # board first
        verify((30, 765, 219, 787), "0d79d58b230d7056ea8ac0cf")  # pending again


def verify_history(evidence, frames):
    from PIL import Image

    paths = {entry["file"][3:-4]: evidence / entry["file"] for entry in frames}

    def region(stage, box):
        with Image.open(paths[stage]) as image:
            return image.crop(box).convert("RGB").tobytes()

    for box in ((344, 309, 681, 646), (696, 309, 856, 469)):
        painted = region("pixels-painted", box)
        for stage in ("pixels-undo", "pixels-cleared"):
            if region(stage, box) == painted:
                raise RuntimeError(f"{stage} did not change {box}")
        for stage in ("pixels-redo", "pixels-clear-cancel", "pixels-clear-undo"):
            if region(stage, box) != painted:
                raise RuntimeError(f"{stage} did not restore {box}")
