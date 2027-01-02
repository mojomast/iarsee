"""Optional Windows visual smoke check. Requires pywin32 and Pillow."""
import ctypes
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile

import win32con as wc
import win32gui as gui
import win32process
import win32service
import win32ui
from PIL import Image, ImageChops


def capture(hwnd, dest):
    x, y, right, bottom = gui.GetWindowRect(hwnd)
    w, h = right - x, bottom - y
    source = gui.GetWindowDC(hwnd)
    dc = win32ui.CreateDCFromHandle(source)
    dest_dc = dc.CreateCompatibleDC()
    bitmap = win32ui.CreateBitmap()
    bitmap.CreateCompatibleBitmap(dc, w, h)
    dest_dc.SelectObject(bitmap)
    try:
        if not ctypes.windll.user32.PrintWindow(hwnd, dest_dc.GetSafeHdc(), 2):
            raise RuntimeError("PrintWindow failed")
        image = Image.frombuffer("RGB", (w, h), bitmap.GetBitmapBits(True), "raw", "BGRX", 0, 1)
        image.save(dest)
        print(dest, image.size)
        return image
    finally:
        dest_dc.DeleteDC()
        dc.DeleteDC()
        gui.ReleaseDC(hwnd, source)
        gui.DeleteObject(bitmap.GetHandle())


def main():
    if not __debug__:
        raise RuntimeError("Run smoke checks without Python optimization")
    ctypes.windll.user32.SetProcessDPIAware()
    args = sys.argv[1:]
    if args[:1] == ["--portable"]:
        with tempfile.TemporaryDirectory(dir=Path("target").resolve()) as folder:
            with ZipFile(args[1]) as package:
                package.extractall(folder)
            exe, = Path(folder).glob("*/iarsee.exe")
            extra = args[2:]
            if "--check-scroll" in extra:
                # Always use a fresh profile, even when the caller has an override.
                os.environ["IARSEE_DATA_DIR"] = str(Path(folder) / "scroll-profile")
                evidence = Path(extra[extra.index("--evidence") + 1]) if "--evidence" in extra else Path("target")
                run(exe, ["--behind", "SIZE:840:560", "ESC", "/settings", "WHEEL:-5",
                          "PAGEUP", "PAGEDOWN", "WHEEL:5", "ESC", "/plugin",
                          "WHEEL:-4", "PAGEDOWN", "WHEEL:50"], exe.parent, check_scroll=True, evidence=evidence)
            else:
                run(exe, extra, exe.parent)
            return
    profile = "release" if args[:1] == ["--release"] else "debug"
    if profile == "release":
        args = args[1:]
    exe = next((Path("target") / profile).glob("iarsee.exe"))
    run(exe, args)


def run(exe, args, cwd=None, check_scroll=False, evidence=Path("target")):
    launch = [exe]
    behind = "--behind" in args
    if behind:
        args.remove("--behind")
    if "--watch-plugins" in args:
        launch.append("--watch-plugins")
        args.remove("--watch-plugins")
    while cwd and args and args[0] in {"--spark", "--poll", "--beacon", "--isolated-poll", "--isolated-spark"}:
        app = args[0].split("-")[-1]
        flag = "--isolated-app" if "isolated" in args[0] else "--native-app"
        launch += [flag, cwd / "plugins" / app / f"{app}.exe"]
        args = args[1:]
    startup = subprocess.STARTUPINFO()
    if behind:
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = wc.SW_SHOWNOACTIVATE
    process = subprocess.Popen(launch, cwd=cwd, startupinfo=startup)
    hwnd = main_window = None
    try:
        def desktop(thread):
            return win32service.GetUserObjectInformation(
                win32service.GetThreadDesktop(thread), win32service.UOI_NAME)

        expected_desktop = desktop(ctypes.windll.kernel32.GetCurrentThreadId())

        def owned(handle):
            thread, pid = win32process.GetWindowThreadProcessId(handle)
            return pid == process.pid and desktop(thread) == expected_desktop

        windows = []
        def collect(handle, _):
            if win32process.GetWindowThreadProcessId(handle)[1] == process.pid and gui.IsWindowVisible(handle):
                windows.append(handle)

        def enumerate_windows():
            # Avoid querying desktop handles inside EnumWindows callbacks.
            # pywin32 may otherwise propagate a stale desktop error.
            ctypes.windll.kernel32.SetLastError(0)
            gui.EnumWindows(collect, None)
            if any(not owned(handle) for handle in windows):
                raise RuntimeError("App window is on a different desktop")
        deadline = time.monotonic() + 30
        while not hwnd:
            if process.poll() is not None:
                raise RuntimeError(f"iarsee exited during launch: {process.returncode}")
            if time.monotonic() >= deadline:
                raise TimeoutError("No iarsee window on the expected desktop")
            windows.clear()
            enumerate_windows()
            hwnd = next((h for h in windows if "iarsee" in gui.GetWindowText(h)), None)
            if not hwnd:
                time.sleep(.1)
        # Let GPUI finish the first paint before testing caption hit targets.
        time.sleep(.8)
        if not owned(hwnd):
            raise RuntimeError("Window ownership changed before capture")
        main_window = hwnd
        if behind:
            gui.SetWindowPos(hwnd, wc.HWND_BOTTOM, 0, 0, 0, 0,
                             wc.SWP_NOMOVE | wc.SWP_NOSIZE | wc.SWP_NOACTIVATE)
        # Ask Windows which parts of this specific app window are native caption targets.
        scale = ctypes.windll.user32.GetDpiForWindow(hwnd) / 96
        width = gui.GetClientRect(hwnd)[2]
        for name, x, expected in (("drag", width // 2, wc.HTCAPTION),
                                 ("minimize", width - round(85 * scale), wc.HTMINBUTTON),
                                 ("maximize", width - round(51 * scale), wc.HTMAXBUTTON),
                                 ("close", width - round(17 * scale), wc.HTCLOSE)):
            y = round(17 * scale)
            gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, 0, x | (y << 16))
            sx, sy = gui.ClientToScreen(hwnd, (x, y))
            code = gui.SendMessage(hwnd, wc.WM_NCHITTEST, 0, (sx & 65535) | ((sy & 65535) << 16))
            print(name, code)
            assert code == expected, (name, code, expected)
        gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, 0, width // 2 | (round(17 * scale) << 16))
        time.sleep(.15)
        prefix = evidence / ("dialog-scroll" if check_scroll else "preview")
        capture(hwnd, f"{prefix}.png")
        keys = {"F1": wc.VK_F1, "F10": wc.VK_F10, "ESC": wc.VK_ESCAPE, "RIGHT": wc.VK_RIGHT,
                "DOWN": wc.VK_DOWN, "ENTER": wc.VK_RETURN, "UP": wc.VK_UP,
                "SPACE": wc.VK_SPACE, "LEFT": wc.VK_LEFT, "TAB": wc.VK_TAB,
                "PAGEUP": wc.VK_PRIOR, "PAGEDOWN": wc.VK_NEXT}
        keys.update({f"F{n}": wc.VK_F1 + n - 1 for n in range(2, 10)})
        for i, command in enumerate(args):
            if not owned(hwnd):
                raise RuntimeError("Window ownership changed during smoke checks")
            if command in ("POPOUT", "DETACHED"):
                windows.clear()
                enumerate_windows()
                popout = next(h for h in windows if h != main_window and "iarsee" in gui.GetWindowText(h))
                if command == "DETACHED":
                    hwnd = popout
                capture(popout, f"target/preview-{i}.png")
                continue
            if command == "MAIN":
                hwnd = main_window
            elif command == "CHECK-MAPLE" and cwd:
                for leaf in ("maple.wat", "plugin.toml", "package.toml"):
                    assert (cwd / "plugins/maple" / leaf).read_bytes() == (cwd / "catalog/maple" / leaf).read_bytes()
            elif command == "EDIT-STUDIO" and cwd:
                # Only ever edit a disposable extracted fixture.
                with (cwd / "plugins/studio/studio.wat").open("a", encoding="ascii") as wat:
                    wat.write("\n;; developer reload test\n")
                time.sleep(.6)
            elif command.startswith("WAIT:"):
                time.sleep(float(command.split(":")[1]))
            elif command.startswith("SIZE:"):
                w, h = (round(float(n) * scale) for n in command.split(":")[1:])
                gui.SetWindowPos(hwnd, 0, 0, 0, w, h,
                                 wc.SWP_NOMOVE | wc.SWP_NOACTIVATE | wc.SWP_NOZORDER)
            elif command.startswith("WHEEL:"):
                # Send to the disposable app only. WM_MOUSEWHEEL uses screen coordinates.
                ticks = int(command.split(":")[1])
                _, _, w, h = gui.GetClientRect(hwnd)
                x, y = w // 2, h // 2
                gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, 0, x | (y << 16))
                sx, sy = gui.ClientToScreen(hwnd, (x, y))
                for _ in range(abs(ticks)):
                    gui.SendMessage(hwnd, wc.WM_MOUSEWHEEL, (120 if ticks > 0 else -120) << 16,
                                    (sx & 65535) | ((sy & 65535) << 16))
                    time.sleep(.04)
            elif command.startswith(("CLICK:", "DRAG:", "RIGHTCLICK:")):
                # Coordinates in logical client pixels, independent of Windows scaling.
                points = [round(float(n)*scale) for n in command.split(":")[1:]]
                pos = points[0] | (points[1] << 16)
                gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, 0, pos)
                right = command.startswith("RIGHTCLICK:")
                gui.SendMessage(hwnd, wc.WM_RBUTTONDOWN if right else wc.WM_LBUTTONDOWN,
                                wc.MK_RBUTTON if right else wc.MK_LBUTTON, pos)
                if len(points) == 4:
                    pos = points[2] | (points[3] << 16)
                    gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, wc.MK_LBUTTON, pos)
                gui.SendMessage(hwnd, wc.WM_RBUTTONUP if right else wc.WM_LBUTTONUP, 0, pos)
            elif command.startswith("TYPE:"):
                for char in command.removeprefix("TYPE:"):
                    gui.PostMessage(hwnd, wc.WM_CHAR, ord(char), 1)
            else:
                if command not in keys:
                    for char in command:
                        gui.PostMessage(hwnd, wc.WM_CHAR, ord(char), 1)
                    time.sleep(.25)
                key = keys.get(command, wc.VK_RETURN)
                gui.PostMessage(hwnd, wc.WM_KEYDOWN, key, 1)
                gui.PostMessage(hwnd, wc.WM_KEYUP, key, 1)
            time.sleep(.65)
            image = capture(hwnd, f"{prefix}-{i}.png")
            if check_scroll and i >= 2:
                # Ignore the animated background, title bar, footer and scrollbar.
                x, y = image.width // 2, image.height // 2
                dx, dy = round(174 * scale), round(163 * scale)
                body = image.crop((x - dx, y - dy, x + dx, y + dy))
                if i in (2, 8):
                    top = body
                elif i != 7:
                    changed = sum(ImageChops.difference(top, body).convert("L").histogram()[40:])
                    expected = i in (3, 5, 9, 10)
                    if (changed > body.width * body.height * .01) != expected:
                        raise AssertionError(f"Unexpected scroll position after {command} at step {i}")
    finally:
        if main_window and gui.IsWindow(main_window) and owned(main_window):
            gui.PostMessage(main_window, wc.WM_CLOSE, 0, 0)
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=3)


if __name__ == "__main__":
    main()
