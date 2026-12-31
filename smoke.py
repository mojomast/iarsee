"""Optional Windows visual smoke check. Requires pywin32 and Pillow."""
import ctypes
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from zipfile import ZipFile

import win32con as wc
import win32gui as gui
import win32process
import win32ui
from PIL import Image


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
    finally:
        dest_dc.DeleteDC()
        dc.DeleteDC()
        gui.ReleaseDC(hwnd, source)
        gui.DeleteObject(bitmap.GetHandle())


def main():
    ctypes.windll.user32.SetProcessDPIAware()
    args = sys.argv[1:]
    if args[:1] == ["--portable"]:
        with tempfile.TemporaryDirectory(dir=Path("target").resolve()) as folder:
            with ZipFile(args[1]) as package:
                package.extractall(folder)
            exe, = Path(folder).glob("*/iarsee.exe")
            run(exe, args[2:], exe.parent)
        return
    profile = "release" if args[:1] == ["--release"] else "debug"
    if profile == "release":
        args = args[1:]
    exe = next((Path("target") / profile).glob("iarsee.exe"))
    run(exe, args)


def run(exe, args, cwd=None):
    launch = [exe]
    while cwd and args and args[0] in {"--spark", "--poll", "--beacon"}:
        app = args[0][2:]
        launch += ["--native-app", cwd / "plugins" / app / f"{app}.exe"]
        args = args[1:]
    process = subprocess.Popen(launch, cwd=cwd)
    hwnd = None
    try:
        try:
            code = process.wait(timeout=2.5)
            raise RuntimeError(f"iarsee exited during launch: {code}")
        except subprocess.TimeoutExpired:
            pass
        windows = []
        def collect(handle, _):
            if gui.IsWindowVisible(handle) and win32process.GetWindowThreadProcessId(handle)[1] == process.pid:
                windows.append(handle)
            return True
        gui.EnumWindows(collect, None)
        hwnd = next(h for h in windows if "iarsee" in gui.GetWindowText(h))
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
        capture(hwnd, "target/preview.png")
        keys = {"F1": wc.VK_F1, "F10": wc.VK_F10, "ESC": wc.VK_ESCAPE, "RIGHT": wc.VK_RIGHT,
                "DOWN": wc.VK_DOWN, "ENTER": wc.VK_RETURN, "UP": wc.VK_UP}
        for i, command in enumerate(args):
            if command.startswith("CLICK:") or command.startswith("DRAG:"):
                # Coordinates in logical client pixels, independent of Windows scaling.
                points = [round(float(n)*scale) for n in command.split(":")[1:]]
                pos = points[0] | (points[1] << 16)
                gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, 0, pos)
                gui.SendMessage(hwnd, wc.WM_LBUTTONDOWN, wc.MK_LBUTTON, pos)
                if len(points) == 4:
                    pos = points[2] | (points[3] << 16)
                    gui.SendMessage(hwnd, wc.WM_MOUSEMOVE, wc.MK_LBUTTON, pos)
                gui.SendMessage(hwnd, wc.WM_LBUTTONUP, 0, pos)
            else:
                if command not in keys:
                    for char in command:
                        gui.PostMessage(hwnd, wc.WM_CHAR, ord(char), 1)
                    time.sleep(.25)
                key = keys.get(command, wc.VK_RETURN)
                gui.PostMessage(hwnd, wc.WM_KEYDOWN, key, 1)
                gui.PostMessage(hwnd, wc.WM_KEYUP, key, 1)
            time.sleep(.65)
            capture(hwnd, f"target/preview-{i}.png")
    finally:
        if hwnd and gui.IsWindow(hwnd):
            gui.PostMessage(hwnd, wc.WM_CLOSE, 0, 0)
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=3)


if __name__ == "__main__":
    main()
