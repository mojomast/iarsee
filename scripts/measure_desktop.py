"""Measure a trusted Windows ZIP in a disposable workspace."""
import argparse
import ctypes
from ctypes import wintypes
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import stat
import subprocess
import sys
import tempfile
import time
import zipfile


ROOT = Path(__file__).resolve().parent.parent


def extract(archive, destination):
    with zipfile.ZipFile(archive) as z:
        entries = z.infolist()
        seen = set()
        for entry in entries:
            name = entry.filename
            p = PurePosixPath(name)
            mode = entry.external_attr >> 16
            parts = name.rstrip("/").split("/")
            reserved = {"CON", "PRN", "AUX", "NUL"} | {
                f"{prefix}{n}" for prefix in ("COM", "LPT") for n in range(1, 10)}
            if (not name or "\\" in name or ":" in name or p.is_absolute()
                    or any(part in ("", ".", "..") or part.rstrip(" .") != part
                           or part.split(".")[0].upper() in reserved
                           or any(ord(c) < 32 or c in '<>"|?*' for c in part)
                           for part in parts)
                    or stat.S_ISLNK(mode) or name.lower() in seen):
                raise ValueError(f"unsafe or duplicate ZIP entry: {name!r}")
            seen.add(name.lower())
        if len(entries) > 10000 or sum(e.file_size for e in entries) > 2 * 1024 ** 3:
            raise ValueError("ZIP exceeds extraction limits")
        z.extractall(destination)
        executables = [destination.joinpath(*PurePosixPath(e.filename).parts)
                       for e in entries if PurePosixPath(e.filename).name.lower() == "iarsee.exe"]
        if len(executables) != 1:
            raise ValueError("ZIP must contain exactly one iarsee.exe")
        return executables[0], sum(e.file_size for e in entries)


def measure(archive, seconds, timeout, mode):
    user = ctypes.WinDLL("user32", use_last_error=True)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    psapi = ctypes.WinDLL("psapi", use_last_error=True)
    callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user.EnumWindows.argtypes = [callback, wintypes.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user.IsWindowVisible.argtypes = [wintypes.HWND]
    user.SendMessageTimeoutW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM,
                                          wintypes.LPARAM, wintypes.UINT, wintypes.UINT,
                                          ctypes.POINTER(ctypes.c_size_t)]
    user.SendMessageTimeoutW.restype = wintypes.LPARAM
    kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD)] + [
            (name, ctypes.c_size_t) for name in
            ("PeakWorkingSetSize", "WorkingSetSize", "QuotaPeakPagedPoolUsage",
             "QuotaPagedPoolUsage", "QuotaPeakNonPagedPoolUsage", "QuotaNonPagedPoolUsage",
             "PagefileUsage", "PeakPagefileUsage", "PrivateUsage")]

    psapi.GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD]

    def cpu(handle):
        times = [wintypes.FILETIME() for _ in range(4)]
        if not kernel.GetProcessTimes(handle, *(ctypes.byref(t) for t in times)):
            raise ctypes.WinError(ctypes.get_last_error())
        return sum((t.dwHighDateTime << 32) | t.dwLowDateTime for t in times[2:]) / 1e7

    def window(pid):
        found = []

        @callback
        def visit(hwnd, _):
            owner = wintypes.DWORD()
            user.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
            if owner.value == pid and user.IsWindowVisible(hwnd):
                found.append(hwnd)
            return True
        user.EnumWindows(visit, 0)
        return found[0] if found else None

    def ping(hwnd):
        result = ctypes.c_size_t()
        start = time.perf_counter()
        ok = user.SendMessageTimeoutW(hwnd, 0, 0, 0, 2, 1000, ctypes.byref(result))
        if not ok:
            raise RuntimeError("window did not answer WM_NULL within 1 second")
        return (time.perf_counter() - start) * 1000

    with tempfile.TemporaryDirectory(prefix="measure-desktop-", dir=ROOT) as tmp:
        tmp = Path(tmp)
        exe, unpacked = extract(archive, tmp / "package")
        profile = tmp / "profile"
        profile.mkdir()
        env = os.environ.copy()
        for key in ("IARSEE_DATA_DIR", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
            env[key] = str(profile)
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = 4  # SW_SHOWNOACTIVATE
        started = time.perf_counter()
        # Resolve the bundled themes and plugins just like a portable launch.
        process = subprocess.Popen([str(exe)], cwd=exe.parent, env=env, startupinfo=startup)
        try:
            while True:
                if process.poll() is not None:
                    raise RuntimeError(f"application exited early: {process.returncode}")
                hwnd = window(process.pid)
                if hwnd:
                    try:
                        first_ping = ping(hwnd)
                        break
                    except RuntimeError:
                        pass
                if time.perf_counter() - started >= timeout:
                    raise RuntimeError("timed out waiting for a visible responsive window")
                time.sleep(0.05)
            ready = time.perf_counter() - started
            # Allow initial work to settle before sampling.
            time.sleep(5)
            cpu0, wall0 = cpu(process._handle), time.perf_counter()
            time.sleep(seconds)
            elapsed = time.perf_counter() - wall0
            cpu_seconds = cpu(process._handle) - cpu0
            counters = Counters()
            counters.cb = ctypes.sizeof(counters)
            if not psapi.GetProcessMemoryInfo(process._handle, ctypes.byref(counters), counters.cb):
                raise ctypes.WinError(ctypes.get_last_error())
            latencies = [ping(hwnd) for _ in range(10)]
            with archive.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            return {"mode": mode, "archive_bytes": archive.stat().st_size, "unpacked_bytes": unpacked,
                    "sha256": digest,
                    "pid": process.pid, "visible_responsive_seconds": ready,
                    "first_wm_null_ms": first_ping, "idle_sample_seconds": elapsed,
                    "idle_cpu_percent_one_core": 100 * cpu_seconds / elapsed,
                    "working_set_bytes": counters.WorkingSetSize,
                    "private_bytes": counters.PrivateUsage, "wm_null_ms": latencies}
        finally:
            # Popen retains the original process handle, preventing PID reuse mistakes.
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    modes = parser.add_mutually_exclusive_group(required=True)
    modes.add_argument("--offline-isolated", action="store_true",
                       help="attest that external networking is independently blocked")
    modes.add_argument("--local-lab", action="store_true",
                       help="trust this build to start offline; network is not blocked or monitored")
    parser.add_argument("--seconds", type=float, default=10)
    parser.add_argument("--timeout", type=float, default=60)
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows only")
    if args.seconds <= 0 or args.timeout <= 0:
        parser.error("durations must be positive")
    try:
        mode = "local-lab" if args.local_lab else "offline-isolated"
        print(json.dumps(measure(args.archive.resolve(strict=True), args.seconds, args.timeout, mode), indent=2))
    except (OSError, ValueError, RuntimeError, zipfile.BadZipFile, subprocess.TimeoutExpired) as exc:
        print(f"measurement failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
