"""Operator-assisted Windows Rooms smoke using two disposable instances."""
import argparse
import ctypes
from ctypes import wintypes
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time


ROOT = Path(__file__).resolve().parent.parent
CHANNEL = "#rooms-lab"


def empty_clipboard_required():
    # This reads only the format count, never clipboard contents.
    user = ctypes.WinDLL("user32", use_last_error=True)
    if not user.OpenClipboard(None):
        raise RuntimeError("cannot inspect clipboard; close other clipboard users")
    try:
        if user.CountClipboardFormats() != 0:
            raise RuntimeError("clipboard is not empty; use an empty disposable desktop")
    finally:
        user.CloseClipboard()


class IrcFixture:
    """Minimal localhost IRC fixture, not a general IRC server."""
    def __init__(self):
        self.listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(4)
        self.listener.settimeout(0.2)
        self.port = self.listener.getsockname()[1]
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.lines = []
        self.clients = []
        self.threads = []

    def start(self):
        self.thread = threading.Thread(target=self.accept, daemon=True)
        self.thread.start()

    def accept(self):
        while not self.stop.is_set():
            try:
                conn, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with self.lock:
                self.clients.append(conn)
            thread = threading.Thread(target=self.serve, args=(conn,), daemon=True)
            self.threads.append(thread)
            thread.start()

    def serve(self, conn):
        nick, user, welcomed, pending = None, False, False, b""
        conn.settimeout(0.2)

        def send(text):
            conn.sendall((text + "\r\n").encode("utf-8"))

        try:
            while not self.stop.is_set():
                try:
                    chunk = conn.recv(4096)
                except socket.timeout:
                    continue
                if not chunk:
                    break
                pending += chunk
                if len(pending) > 65536:
                    break
                while b"\n" in pending:
                    raw, pending = pending.split(b"\n", 1)
                    raw = raw.rstrip(b"\r")
                    with self.lock:
                        self.lines.append(raw)
                    text = raw.decode("utf-8", "replace")
                    parts = text.split()
                    if not parts:
                        continue
                    cmd = parts[0].upper()
                    if cmd == "CAP" and len(parts) > 1 and parts[1].upper() == "LS":
                        send(":localhost CAP * LS :")
                    elif cmd == "CAP" and len(parts) > 1 and parts[1].upper() == "REQ":
                        send(":localhost CAP * NAK :" + " ".join(parts[2:]).lstrip(":"))
                    elif cmd == "NICK" and len(parts) > 1:
                        nick = parts[1].lstrip(":")
                    elif cmd == "USER":
                        user = True
                    elif cmd == "PING":
                        send(":localhost PONG localhost :" + parts[-1].lstrip(":"))
                    elif cmd == "JOIN" and len(parts) > 1 and parts[1].lstrip(":").lower() == CHANNEL:
                        send(f":{nick}!lab@localhost JOIN :{CHANNEL}")
                        send(f":localhost 353 {nick} = {CHANNEL} :{nick}")
                        send(f":localhost 366 {nick} {CHANNEL} :End of names")
                    if user and nick and not welcomed:
                        send(f":localhost 001 {nick} :Welcome to the local Rooms fixture")
                        send(f":localhost 005 {nick} CHANTYPES=# :Supported")
                        send(f":localhost 376 {nick} :End of MOTD")
                        welcomed = True
        except OSError:
            pass
        finally:
            conn.close()

    def received(self):
        with self.lock:
            return list(self.lines)

    def close(self):
        self.stop.set()
        self.listener.close()
        with self.lock:
            clients = list(self.clients)
        for conn in clients:
            try:
                conn.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self.thread.join(timeout=2)
        for thread in self.threads:
            thread.join(timeout=2)


def confirm(prompt):
    if input(prompt + "\nType YES to confirm, anything else to fail: ").strip() != "YES":
        raise RuntimeError("operator did not confirm: " + prompt)


def wait_window(process, timeout=45):
    user = ctypes.WinDLL("user32", use_last_error=True)
    callback = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user.EnumWindows.argtypes = [callback, wintypes.LPARAM]
    user.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user.IsWindowVisible.argtypes = [wintypes.HWND]
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if process.poll() is not None:
            raise RuntimeError(f"PID {process.pid} exited before a window appeared")
        found = []

        @callback
        def visit(hwnd, _):
            pid = wintypes.DWORD()
            user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
            if pid.value == process.pid and user.IsWindowVisible(hwnd):
                found.append(hwnd)
            return True

        if not user.EnumWindows(visit, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        if found:
            return found[0]
        time.sleep(0.1)
    raise RuntimeError(f"timed out waiting for PID {process.pid}'s visible window")


def scan_profiles(profiles, markers):
    needles = [(marker.encode("utf-8"), marker.encode("utf-16le")) for marker in markers]
    for profile in profiles:
        for directory, dirs, files in os.walk(profile, followlinks=False, onerror=lambda e: (_ for _ in ()).throw(e)):
            for name in dirs + files:
                path = Path(directory) / name
                if path.is_symlink() or getattr(path.stat(), "st_file_attributes", 0) & 0x400:
                    raise RuntimeError(f"linked or reparse-point profile entry: {path}")
            for name in files:
                path = Path(directory) / name
                data = path.read_bytes()
                if any(needle in data for pair in needles for needle in pair):
                    raise RuntimeError(f"synthetic room plaintext found in profile: {path}")


def main():
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="Use only on a disposable desktop: the operator copies a card and invitation, "
               "which may remain in clipboard history. The script never reads or clears clipboard contents. "
               "Visual results are operator-confirmed; the profile scan finds exact UTF-8/UTF-16LE markers only.")
    parser.add_argument("exe", type=Path, help="trusted integrated Windows iarsee.exe")
    parser.add_argument("--disposable-desktop-clipboard", action="store_true",
                        help="permit operator to copy room credentials on an initially empty disposable clipboard")
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Windows only")
    if not args.disposable_desktop_clipboard:
        parser.error("Rooms setup requires --disposable-desktop-clipboard on a disposable desktop")
    exe = args.exe.resolve(strict=True)
    if not exe.is_file() or exe.name.lower() != "iarsee.exe":
        parser.error("exe must be a trusted iarsee.exe")
    empty_clipboard_required()
    marker_a = "ROOMS-SMOKE-A-" + secrets.token_hex(12)
    marker_b = "ROOMS-SMOKE-B-" + secrets.token_hex(12)
    processes = []
    fixture = IrcFixture()
    fixture.start()
    try:
        with tempfile.TemporaryDirectory(prefix="rooms-smoke-", dir=ROOT) as tmp:
            profiles = [Path(tmp) / "host", Path(tmp) / "guest"]
            try:
                for label, profile in zip(("host", "guest"), profiles):
                    profile.mkdir()
                    env = os.environ.copy()
                    for key in ("IARSEE_DATA_DIR", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "TEMP", "TMP"):
                        env[key] = str(profile)
                    process = subprocess.Popen([str(exe)], cwd=profile, env=env)
                    processes.append(process)
                    hwnd = wait_window(process)
                    print(f"{label}: PID {process.pid}, window handle {hwnd}, data {profile}", flush=True)
                confirm(f"In the HOST instance connect IRC without TLS to 127.0.0.1 port {fixture.port}, "
                        f"join {CHANNEL}, and leave that IRC view available. No external IRC server.")
                lines = fixture.received()
                if not any(line.upper().startswith(b"JOIN ") and CHANNEL.encode() in line.lower() for line in lines):
                    raise RuntimeError("local IRC fixture did not receive a JOIN for the test channel")
                confirm("Open Rooms in both owned instances. Use temporary identities throughout; do not "
                        "save or restore an identity. On guest choose Join room and copy its public "
                        "device card; paste it into host Create room. Use display names Host and Guest, "
                        "host address exactly 127.0.0.1. Compare full fingerprints. Create and copy the "
                        "invitation on host, paste on guest; verify its preview is 127.0.0.1 and compare "
                        "the host fingerprint before joining. Confirm both show the direct TLS chat.")
                confirm(f"Send this exact synthetic text in HOST Rooms: {marker_a}\n"
                        "Confirm GUEST Rooms visibly displays the exact text and host shows delivery.")
                confirm(f"Send this exact synthetic text in GUEST Rooms: {marker_b}\n"
                        "Confirm HOST Rooms visibly displays the exact text and guest shows delivery.")
                scan_profiles(profiles, (marker_a, marker_b))
                confirm("Choose Leave room on host. On guest verify the peer left, then discard the live "
                        "chat and draft. Inspect the host's local IRC channel and other "
                        "visible IRC views: neither synthetic text is displayed there. Confirm both rooms "
                        "were left and the texts are absent from IRC.")
                for process in processes:
                    if process.poll() is not None:
                        raise RuntimeError(f"PID {process.pid} exited before checks completed")
                scan_profiles(profiles, (marker_a, marker_b))
                incoming = fixture.received()
                if any(marker.encode() in line for marker in (marker_a, marker_b) for line in incoming):
                    raise RuntimeError("room plaintext reached the local IRC fixture")
            finally:
                errors = []
                for process in processes:
                    try:
                        if process.poll() is None:
                            process.terminate()
                            process.wait(timeout=10)
                    except (OSError, subprocess.TimeoutExpired) as exc:
                        errors.append(f"PID {process.pid}: {exc}")
                if errors:
                    raise RuntimeError("owned process cleanup failed: " + "; ".join(errors))
            scan_profiles(profiles, (marker_a, marker_b))
            print("PASS: operator confirmed delivery and IRC display; fixture saw no marker; "
                  "profile file scan found no UTF-8/UTF-16LE marker.")
    finally:
        fixture.close()
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, RuntimeError, subprocess.TimeoutExpired, EOFError) as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        sys.exit(1)
