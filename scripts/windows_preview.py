"""Run visual checks for a trusted development ZIP on a private Windows desktop."""
import argparse
from contextlib import redirect_stdout
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import uuid

import win32api
import win32con
import win32event
import win32gui
import win32job
import win32process
import win32service


ROOT = Path(__file__).resolve().parents[1]


def desktop_name(thread):
    desktop = win32service.GetThreadDesktop(thread)
    return win32service.GetUserObjectInformation(desktop, win32service.UOI_NAME)


def creator_window(process):
    windows = []

    def collect(hwnd, _):
        if (win32process.GetWindowThreadProcessId(hwnd)[1] == process.pid
                and win32gui.IsWindowVisible(hwnd)
                and win32gui.GetWindowText(hwnd).startswith("iarsee ")):
            windows.append(hwnd)

    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"iarsee exited during launch: {process.returncode}")
        ctypes.windll.kernel32.SetLastError(0)
        win32gui.EnumWindows(collect, None)
        if windows:
            if len(windows) != 1:
                raise RuntimeError("Expected one visible iarsee window")
            return windows[0]
        time.sleep(.1)
    raise TimeoutError("No creator window on the private desktop")


def exercise_pixels(key, snapshot):
    # Spiral inward from the top left, leaving brush 9 in the center.
    right, down = win32con.VK_RIGHT, win32con.VK_DOWN
    left, up = win32con.VK_LEFT, win32con.VK_UP
    for brush, move in enumerate((None, right, right, down, down, left, left, up, right), 1):
        if move is not None:
            key(move)
        key(ord(str(brush)))
        key(win32con.VK_SPACE)
        time.sleep(.1)
    key(right)
    key(right)  # Park the cursor outside the pattern for the history captures.
    snapshot("pixels-painted")
    for shortcut, stage in (("Z", "undo"), ("R", "redo"), ("X", "clear-prompt"),
                            ("N", "clear-cancel"), ("XY", "cleared"), ("Z", "clear-undo")):
        for letter in shortcut:
            key(ord(letter))
            time.sleep(.1)
        snapshot("pixels-" + stage)


def creator_walkthrough(process, name, evidence, capture, journey=False):
    hwnd = creator_window(process)

    def safe_window():
        if process.poll() is not None or not win32gui.IsWindow(hwnd):
            return False
        thread, pid = win32process.GetWindowThreadProcessId(hwnd)
        return (pid == process.pid and desktop_name(thread) == name
                and win32gui.GetForegroundWindow() != hwnd)

    def check_window():
        if not safe_window():
            raise RuntimeError("Expected our background window on the private desktop")

    def post(message, value, detail=1):
        check_window()
        win32gui.PostMessage(hwnd, message, value, detail)

    def key(vk):
        post(win32con.WM_KEYDOWN, vk)
        post(win32con.WM_KEYUP, vk)

    frames = []
    started = time.monotonic()

    def snapshot(stage, delay=.75):
        time.sleep(delay)
        check_window()
        path = evidence / f"{len(frames):02d}-{stage}.png"
        elapsed = round((time.monotonic() - started) * 1000)
        with redirect_stdout(None):  # Summarize the series instead of printing each full path.
            image = capture(hwnd, str(path))
        frames.append({"file": path.name, "elapsed_ms": elapsed})
        return image

    check_window()
    style = win32gui.GetWindowLong(hwnd, win32con.GWL_EXSTYLE)
    win32gui.SetWindowLong(hwnd, win32con.GWL_EXSTYLE, style | win32con.WS_EX_NOACTIVATE)
    win32gui.SetWindowPos(hwnd, win32con.HWND_BOTTOM, 0, 0, 0, 0,
                          win32con.SWP_NOMOVE | win32con.SWP_NOSIZE | win32con.SWP_NOACTIVATE)
    try:
        time.sleep(.8)  # Wait for the welcome screen's first paint.
        key(win32con.VK_ESCAPE)
        composer = snapshot("composer")
        for command in ("/appstudio", "/workspaces", "/pixels"):
            for char in command:
                post(win32con.WM_CHAR, ord(char))
            stage = command[1:]
            snapshot(stage + "-typed", .32)
            key(win32con.VK_RETURN)
            image = snapshot(stage)
            if journey and command != "/pixels":
                from scripts.creator_journey import exercise
                exercise(hwnd, stage, image, post, snapshot)
            if command == "/pixels":
                exercise_pixels(key, snapshot)
            key(win32con.VK_ESCAPE)
            back = snapshot(stage + "-back")
            if journey:
                # Ignore the composer caret, window chrome and status clocks.
                area = (320, 110, 1170, 800)
                if back.crop(area).tobytes() != composer.crop(area).tobytes():
                    raise RuntimeError(f"Escape did not restore the Lab after {stage}")
        if journey:
            from scripts.creator_journey import verify_history
            verify_history(evidence, frames)
        return frames
    finally:
        if safe_window():
            win32gui.PostMessage(hwnd, win32con.WM_CLOSE, 0, 0)


def run_creator(name, archive, evidence, journey=False):
    # Check membership, then release our reference so the parent's job close
    # still kills the entire tree if PrintWindow or the application hangs.
    job = win32job.OpenJobObject(win32job.JOB_OBJECT_QUERY, False, name + "-processes")
    try:
        if not win32job.IsProcessInJob(win32api.GetCurrentProcess(), job):
            raise RuntimeError("Private desktop job required")
    finally:
        job.Close()

    sys.path.insert(0, str(ROOT))
    from scripts.measure_desktop import extract
    from smoke import capture

    ctypes.windll.user32.SetProcessDPIAware()
    with tempfile.TemporaryDirectory(dir=evidence) as folder:
        exe, _ = extract(archive, Path(folder) / "package")
        profile = Path(folder) / "profile"
        profile.mkdir()
        env = {k: v for k, v in os.environ.items() if not k.startswith("IARSEE_")}
        for key in ("IARSEE_DATA_DIR", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
            env[key] = str(profile)
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = win32con.SW_SHOWNOACTIVATE
        process = subprocess.Popen([exe], cwd=exe.parent, env=env, startupinfo=startup)
        try:
            frames = creator_walkthrough(process, name, evidence, capture, journey)
        finally:
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.terminate()
                process.wait(timeout=4)
    (evidence / "creator.json").write_text(json.dumps(frames, indent=2), encoding="utf-8")


def run_checks(name, archive, evidence, creator=False):
    if not name.startswith("iarsee-qa-") or desktop_name(win32api.GetCurrentThreadId()) != name:
        raise RuntimeError("Private desktop required")
    # Children inherit the harness desktop. Never switch the input desktop.
    if creator:
        return run_creator(name, archive, evidence, creator == "journey")
    with (evidence / "smoke.log").open("x", encoding="utf-8") as log:
        subprocess.run(
            [sys.executable, "-B", ROOT / "smoke.py", "--portable", archive,
             "--check-scroll", "--evidence", evidence],
            cwd=ROOT, check=True, stdout=log, stderr=subprocess.STDOUT, timeout=100,
        )
    result = subprocess.check_output(
        [sys.executable, "-B", ROOT / "scripts" / "measure_desktop.py", archive, "--local-lab"],
        cwd=ROOT, timeout=100,
    )
    metrics = json.loads(result)
    (evidence / "metrics.json").write_text(json.dumps(metrics, indent=2), encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--creator", action="store_true",
                        help="capture creator overlays for visual review instead of scroll and metrics checks")
    mode.add_argument("--creator-journey", dest="creator", action="store_const", const="journey",
                      help="also verify the 125%% Windows Studio and workspace interaction fixtures")
    parser.add_argument("--child", metavar="DESKTOP")
    args = parser.parse_args()
    archive = args.archive.resolve(strict=True)
    name = args.child or "iarsee-qa-" + uuid.uuid4().hex
    evidence = ROOT / "target" / name
    if args.child:
        run_checks(name, archive, evidence, args.creator)
        return

    evidence.mkdir(parents=True)
    print(f"Private desktop evidence: {evidence}", flush=True)
    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    job = win32job.CreateJobObject(None, name + "-processes")
    try:
        info = win32job.QueryInformationJobObject(job, win32job.JobObjectExtendedLimitInformation)
        info["BasicLimitInformation"]["LimitFlags"] |= win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        win32job.SetInformationJobObject(job, win32job.JobObjectExtendedLimitInformation, info)
        startup = win32process.STARTUPINFO()
        startup.lpDesktop = name
        child = [sys.executable, "-B", Path(__file__).resolve(), archive, "--child", name]
        if args.creator:
            child.append("--creator-journey" if args.creator == "journey" else "--creator")
        command = subprocess.list2cmdline(child)
        process, thread, _, _ = win32process.CreateProcess(
            sys.executable, command, None, None, True, win32con.CREATE_SUSPENDED, None, str(ROOT), startup
        )
        try:
            try:
                win32job.AssignProcessToJobObject(job, process)
                win32process.ResumeThread(thread)
            except Exception:
                win32process.TerminateProcess(process, 1)
                raise
            finally:
                thread.Close()
            if win32event.WaitForSingleObject(process, 215_000) != win32event.WAIT_OBJECT_0:
                raise TimeoutError("Private desktop verification timed out")
            if win32process.GetExitCodeProcess(process):
                raise RuntimeError("Private desktop checks failed. Inspect the evidence folder.")
        finally:
            process.Close()
    finally:
        job.Close()
        desktop.CloseDesktop()
    if args.creator:
        manifest = evidence / "creator.json"
        frames = json.loads(manifest.read_text(encoding="utf-8"))
        checks = "Studio votes and save, workspace copy, sprite history" if args.creator == "journey" else "overlays and sprite captures"
        print(f"{len(frames)} frames through {frames[-1]['elapsed_ms']} ms "
              f"({checks}, Esc). Review: {manifest}")
    else:
        print((evidence / "metrics.json").read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()
