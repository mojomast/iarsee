"""Offline Windows GPUI evidence for a trusted iarsee.exe or development ZIP.

Requires pywin32, Pillow and local Windows English OCR. Use an offline Windows
test session. The supplied source commit is an operator assertion; the artifact,
executed file, harness and PNGs are measured separately. No provisioning.
"""
import argparse
from contextlib import redirect_stdout
import ctypes
from datetime import datetime, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import uuid


ROOT = Path(__file__).resolve().parents[1]
PANELS = {
    "mailbox": ("protected mailbox", "saving or restoring", "original device"),
    "group": ("group rooms", "group host unavailable", "checkpoint review"),
}


class Blocked(Exception):
    """Only fixed categories from this module may reach a report."""


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def environment(profile):
    env = {k: os.environ[k] for k in ("SYSTEMROOT", "WINDIR", "SYSTEMDRIVE") if k in os.environ}
    for key in ("IARSEE_DATA_DIR", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
        env[key] = str(profile)
    env["USERNAME"] = "RoomsFixture"
    return env


# Windows PowerShell 5.1, local WinRT only. Return a tiny vocabulary to Python;
# never emit recognized text, paths or diagnostics into the report.
OCR = r"""
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap,Windows.Graphics.Imaging,ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult,Windows.Foundation,ContentType=WindowsRuntime]
$null = [Windows.Globalization.Language,Windows.Globalization,ContentType=WindowsRuntime]
$method = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.IsGenericMethod -and
    $_.GetParameters().Count -eq 1 -and $_.GetGenericArguments().Count -eq 1
} | Select-Object -First 1
function WaitResult($operation, $type) {
    $task = $method.MakeGenericMethod($type).Invoke($null, @($operation))
    $task.GetAwaiter().GetResult()
}
$memory = [System.IO.MemoryStream]::new()
[Console]::OpenStandardInput().CopyTo($memory)
$memory.Position = 0
$stream = [System.IO.WindowsRuntimeStreamExtensions]::AsRandomAccessStream($memory)
$decoder = WaitResult ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = WaitResult ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage([Windows.Globalization.Language]::new('en-US'))
$result = WaitResult ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
$words = foreach ($line in $result.Lines) {
    foreach ($word in $line.Words) {
        $b = $word.BoundingRect
        $text = $word.Text.ToLowerInvariant() -replace '[^a-z]', ''
        if ($text -notin ('private','lan','room','group','rooms','mailbox',
            'protected','saving','or','restoring','original','device','host','unavailable',
            'checkpoint','review')) { $text = '_' }
        ,@($text, [int]($b.X+$b.Width/2), [int]($b.Y+$b.Height/2))
    }
}
ConvertTo-Json -InputObject @($words) -Compress
"""


def recognize(image, profile):
    # Enlarge small GPUI labels for OCR only. Keep evidence at native size.
    scale = 2 if max(image.size) <= 2000 else 1
    if scale == 2:
        image = image.resize((image.width * scale, image.height * scale))
    data = io.BytesIO()
    image.save(data, format="PNG")
    try:
        shell = Path(os.environ["SYSTEMROOT"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        result = subprocess.run(
            [shell, "-NoLogo", "-NonInteractive", "-NoProfile", "-Command", OCR],
            env=environment(profile), cwd=profile, input=data.getvalue(),
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, check=True,
            creationflags=subprocess.CREATE_NO_WINDOW, timeout=15,
        )
        return [(label, x // scale, y // scale) for label, x, y in json.loads(result.stdout)]
    except (OSError, ValueError, subprocess.SubprocessError):
        raise Blocked("local-ocr-unavailable") from None


def require(words, phrases):
    text = " " + " ".join(w[0] for w in words) + " "
    if not all(f" {phrase} " in text for phrase in phrases):
        raise Blocked("unexpected-panel")


def button(words, size, panel):
    require(words, ("private lan room", "group rooms"))
    points = []
    for label in ("group", "rooms", "mailbox"):
        matches = [(x, y) for text, x, y in words if text == label]
        if len(matches) != 1 and label != "rooms":
            raise Blocked("ambiguous-control")
        points.append(matches)
    (gx, gy), (mx, my) = points[0][0], points[2][0]
    width, height = size
    if not (width * .1 < gx < mx < width * .9 and height * .1 < gy < height * .9
            and abs(my - gy) <= 6 and mx - gx < width * .32
            and any(gx < x < mx and abs(y - gy) <= 6 for x, y in points[1])):
        raise Blocked("unexpected-layout")
    return {"group": (gx, gy), "mailbox": (mx, my)}[panel]


def owned(process, hwnd, thread, desktop, gui, processes, desktop_name):
    if process.poll() is not None or not gui.IsWindow(hwnd) or not gui.IsWindowVisible(hwnd):
        raise Blocked("lost-window")
    tid, pid = processes.GetWindowThreadProcessId(hwnd)
    if (pid != process.pid or tid != thread or desktop_name(tid) != desktop
            or gui.GetForegroundWindow() == hwnd or not gui.GetWindowText(hwnd).startswith("iarsee ")):
        raise Blocked("window-mismatch")


def navigate(process, desktop, panel, profile, evidence):
    import win32con as wc
    import win32gui as gui
    import win32process
    from scripts.windows_preview import creator_window, desktop_name
    from smoke import capture

    start = time.monotonic()
    hwnd = creator_window(process)
    thread, _ = win32process.GetWindowThreadProcessId(hwnd)

    def check():
        owned(process, hwnd, thread, desktop, gui, win32process, desktop_name)

    def post(message, value, detail=1):
        check()
        gui.PostMessage(hwnd, message, value, detail)

    def key(vk):
        post(wc.WM_KEYDOWN, vk)
        post(wc.WM_KEYUP, vk)

    def frame():
        check()
        with redirect_stdout(None):
            image = capture(hwnd, PngBuffer())
        check()
        return image

    def elapsed():
        return round((time.monotonic() - start) * 1000)

    check()
    time.sleep(1)
    key(wc.VK_ESCAPE)
    time.sleep(.6)
    for char in "/rooms":
        post(wc.WM_CHAR, ord(char))
    time.sleep(.35)
    key(wc.VK_RETURN)
    time.sleep(.9)
    home = frame()
    home_ms = elapsed()
    x, y = button(recognize(home, profile), home.size, panel)
    # Recheck the target pixels after OCR, before any activation.
    fresh = frame()
    box = (x - 24, y - 10, x + 24, y + 10)
    if fresh.size != home.size or fresh.crop(box).tobytes() != home.crop(box).tobytes():
        raise Blocked("changed-control")
    left, top, _, _ = gui.GetWindowRect(hwnd)
    a, b = gui.ScreenToClient(hwnd, (left + x, top + y))
    _, _, width, height = gui.GetClientRect(hwnd)
    if not (0 < a < width and 0 < b < height):
        raise Blocked("outside-client")
    point = a | (b << 16)
    post(wc.WM_MOUSEMOVE, 0, point)
    time.sleep(.16)
    post(wc.WM_LBUTTONDOWN, wc.MK_LBUTTON, point)
    time.sleep(.09)
    post(wc.WM_LBUTTONUP, 0, point)
    clicked_ms = elapsed()
    time.sleep(.85)
    image = frame()
    captured_ms = elapsed()
    require(recognize(image, profile), PANELS[panel])
    check()
    output = evidence / (panel + ".png")
    image.save(output)
    post(wc.WM_CLOSE, 0, 0)
    return {"file": output.name, "sha256": digest(output), "pixels": image.size,
            "rooms_ms": home_ms, "click_ms": clicked_ms, "captured_ms": captured_ms,
            "outcome": "saved-device-required" if panel == "mailbox" else "host-unavailable"}


class PngBuffer(io.BytesIO):
    # smoke.capture calls Image.save(dest) and infers the format from dest.name.
    name = "window.png"


def worker(name, artifact, evidence, report):
    import win32api
    import win32con
    import win32job
    sys.path.insert(0, str(ROOT))
    from scripts.windows_preview import desktop_name
    from scripts.measure_desktop import extract

    if desktop_name(win32api.GetCurrentThreadId()) != name:
        raise Blocked("private-desktop-required")
    job = win32job.OpenJobObject(win32job.JOB_OBJECT_QUERY, False, name + "-processes")
    try:
        if not win32job.IsProcessInJob(win32api.GetCurrentProcess(), job):
            raise Blocked("private-job-required")
    finally:
        job.Close()
    ctypes.windll.user32.SetProcessDPIAware()
    with tempfile.TemporaryDirectory(dir=evidence) as folder:
        base = Path(folder)
        local = base / ("input" + artifact.suffix.lower())
        shutil.copyfile(artifact, local)
        if digest(local) != report["artifact_sha256"]:
            raise Blocked("artifact-mismatch")
        exe = extract(local, base / "package")[0] if local.suffix == ".zip" else local
        # Run the standalone binary away from any packaged profiles or plugins.
        binary = base / "iarsee.exe"
        shutil.copyfile(exe, binary)
        report["exe_sha256"] = digest(binary)
        for panel in PANELS:
            profile = base / panel
            profile.mkdir()
            startup = subprocess.STARTUPINFO()
            # The child inherits the verified private desktop from this worker.
            startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            startup.wShowWindow = win32con.SW_SHOWNOACTIVATE
            child = subprocess.Popen([binary], cwd=profile, env=environment(profile),
                                     startupinfo=startup, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                report["steps"][panel] = navigate(child, name, panel, profile, evidence)
            except Blocked as exc:
                report["steps"][panel] = {"blocked": str(exc)}
            finally:
                try:
                    child.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    child.terminate()
                    child.wait(timeout=4)
    return all("file" in step for step in report["steps"].values())


def supervise(name, args):
    # Same non-input desktop and kill-on-close job as windows_preview.py.
    import win32con
    import win32event
    import win32job
    import win32process
    import win32service

    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    try:
        job = win32job.CreateJobObject(None, name + "-processes")
        try:
            kind = win32job.JobObjectExtendedLimitInformation
            info = win32job.QueryInformationJobObject(job, kind)
            info["BasicLimitInformation"]["LimitFlags"] |= win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            win32job.SetInformationJobObject(job, kind, info)
            startup = win32process.STARTUPINFO()
            startup.lpDesktop = name
            cmd = subprocess.list2cmdline([sys.executable, "-B", Path(__file__).resolve(),
                                          *args, "--child", name])
            proc, thread, _, _ = win32process.CreateProcess(
                sys.executable, cmd, None, None, False, win32con.CREATE_SUSPENDED,
                None, str(ROOT), startup)
            try:
                try:
                    win32job.AssignProcessToJobObject(job, proc)
                    win32process.ResumeThread(thread)
                except Exception:
                    win32process.TerminateProcess(proc, 1)
                    raise
                if win32event.WaitForSingleObject(proc, 180_000) != win32event.WAIT_OBJECT_0:
                    raise Blocked("worker-timeout")
                return win32process.GetExitCodeProcess(proc)
            finally:
                thread.Close()
                proc.Close()
        finally:
            job.Close()
    finally:
        desktop.CloseDesktop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--source", required=True, help="operator-declared full build commit")
    parser.add_argument("--child", help=argparse.SUPPRESS)
    args = parser.parse_args()
    args.sha256 = args.sha256.lower()
    if (not re.fullmatch("[0-9a-f]{40}", args.source)
            or not re.fullmatch("[0-9a-f]{64}", args.sha256)
            or args.artifact.suffix.lower() not in (".exe", ".zip")):
        raise Blocked("invalid-provenance")
    if sys.platform != "win32":
        raise Blocked("windows-required")
    name = args.child or "iarsee-qa-" + uuid.uuid4().hex
    if not re.fullmatch("iarsee-qa-[0-9a-f]{32}", name):
        raise Blocked("invalid-worker")
    evidence = ROOT / "target" / name
    if not args.child:
        evidence.mkdir(parents=True)
        print(f"target/{name}/rooms.json", flush=True)
        try:
            code = supervise(name, [args.artifact.resolve(strict=True), "--sha256", args.sha256,
                                    "--source", args.source])
        finally:
            manifest = evidence / "rooms.json"
            if not manifest.exists():
                manifest.write_text('{"status":"worker-unavailable"}', encoding="utf-8")
        return code
    report = {"source_asserted": args.source, "artifact_sha256": args.sha256,
              "harness_sha256": digest(Path(__file__)), "steps": {},
              "started_utc": datetime.now(timezone.utc).isoformat(),
              "scope": "PrintWindow / disposable GPUI / offline prerequisites only"}
    try:
        ok = worker(name, args.artifact, evidence, report)
        report["status"] = "review-required" if ok else "incomplete"
    except Exception as exc:
        report["status"] = str(exc) if isinstance(exc, Blocked) else "worker-unavailable"
        ok = False
    with (evidence / "rooms.json").open("x", encoding="utf-8") as output:
        json.dump(report, output, indent=2)
    return 0 if ok else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:
        sys.exit(str(error) if isinstance(error, Blocked) else "walkthrough unavailable")
