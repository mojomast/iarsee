"""Run visual checks for a trusted development ZIP on a private Windows desktop."""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import uuid

import win32api
import win32con
import win32event
import win32job
import win32process
import win32service


ROOT = Path(__file__).resolve().parents[1]


def run_checks(name, archive, evidence):
    desktop = win32service.GetThreadDesktop(win32api.GetCurrentThreadId())
    current = win32service.GetUserObjectInformation(desktop, win32service.UOI_NAME)
    if not name.startswith("iarsee-qa-") or current != name:
        raise RuntimeError("Private desktop required")
    # Children inherit the harness desktop. Never switch the input desktop.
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
    parser.add_argument("--child", metavar="DESKTOP")
    args = parser.parse_args()
    archive = args.archive.resolve(strict=True)
    name = args.child or "iarsee-qa-" + uuid.uuid4().hex
    evidence = ROOT / "target" / name
    if args.child:
        run_checks(name, archive, evidence)
        return

    evidence.mkdir()
    print(f"Private desktop evidence: {evidence}", flush=True)
    desktop = win32service.CreateDesktop(name, 0, win32con.GENERIC_ALL, None)
    job = win32job.CreateJobObject(None, name + "-processes")
    try:
        info = win32job.QueryInformationJobObject(job, win32job.JobObjectExtendedLimitInformation)
        info["BasicLimitInformation"]["LimitFlags"] |= win32job.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        win32job.SetInformationJobObject(job, win32job.JobObjectExtendedLimitInformation, info)
        startup = win32process.STARTUPINFO()
        startup.lpDesktop = name
        command = subprocess.list2cmdline(
            [sys.executable, "-B", Path(__file__).resolve(), archive, "--child", name]
        )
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
    print((evidence / "metrics.json").read_text(encoding="utf-8"))


if __name__ == "__main__":
    main()
