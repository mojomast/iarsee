"""Offline C27–C34 worksheets. Only hash-fixture opens explicitly named input files."""
from datetime import date
import hashlib
import json
from pathlib import Path, PureWindowsPath
import re
import stat
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lan_evidence as lan


USAGE = """check_connectivity.py matrix | template FULL_SHA | row CELL | validate FULL_SHA
check_connectivity.py validate-packages FULL_SHA | hash-fixture FULL_SHA TARGET ARCHIVE EXECUTABLE
Both validators read bounded ASCII JSON on stdin. See docs/connectivity-qualification.md."""
SCHEMA = "iarsee-connectivity-1"
LIMIT = 256 * 1024
TARGETS = {
    "W": "Windows x64", "LX": "Linux x64 X11", "LW": "Linux x64 Wayland",
    "MI": "macOS Intel", "MA": "macOS Apple silicon",
}
PAIRS = ("W-LX", "W-MA", "LW-MI")
PLATFORMS = {
    "W": ("windows", "x86_64"), "LX": ("linux", "x86_64"), "LW": ("linux", "x86_64"),
    "MI": ("macos", "x86_64"), "MA": ("macos", "aarch64"),
}
FIXTURE_LIMIT = 16 * 1024 * 1024
DIGESTS = ("archive_sha256", "executable_sha256")
TRIO = "W-LW-MA"
PREREQS = ("consent", "disposable_users", "build_verified", "isolation", "independent_devices")
BLOCKERS = ("consent", "equipment", "isolation", "build", "feature", "procedure", "cleanup")
PRACTICE = ("synthetic", "loopback", "process", "vm", "hosted_ci")
UX_METRICS = ("first_task_s", "corrections")
CHECKS = {
    "C27-group": ("roster_review", "offline_member", "creator_exit", "ordered_return",
                  "removed_member_excluded", "fresh_approvals"),
    "C28-mail": ("route_review", "nonoverlap", "queued_not_delivered", "service_restart",
                 "recipient_commit", "lost_ack_once", "reverse_reply"),
    "C29-storage": ("native_backend", "denial_safe", "explicit_restore", "reboot_restore",
                    "wrong_identity_refused", "reviewed_clear"),
    "C30-sync": ("review_scope", "concurrent_edits", "partition", "restart_catchup",
                 "same_state", "revoked_edits_stopped"),
    "C31-server": ("approved_local_service", "wrong_destination_cancelled", "outage_visible",
                   "restart_recovery", "no_public_fallback", "service_stopped"),
    "C32-ux": ("offline_start", "keyboard_only", "focus_return", "screen_reader",
               "scale_200", "platform_controls", "picker_cancel", "clean_import", "irc_isolation"),
    "C32-lan": (),  # All observations, including cleanup, belong to iarsee-lan-1.
    "C33-assistant": ("offline_only", "cancel", "review_changes", "undo", "no_new_grants"),
    "C34-controls": ("inert_source", "decline", "consent", "mute", "focus_loss", "disconnect"),
}


def matrix():
    cells = {}
    for scenario, checks in CHECKS.items():
        if scenario in ("C32-ux", "C29-storage", "C33-assistant"):
            groups = TARGETS
        elif scenario in ("C32-lan", "C34-controls"):
            groups = PAIRS
        else:
            groups = (TRIO,)
        for group in groups:
            targets = group.split("-")
            cells[f"{scenario}:{group}"] = {
                "targets": targets,
                "source": "native" if len(targets) == 1 else "physical",
                "checks": list(checks) + ["cleanup"] if checks else [],
                "metrics": list(UX_METRICS) if scenario == "C32-ux" else [],
                "worksheet": lan.SCHEMA if scenario == "C32-lan" else None,
            }
    return cells


CELLS = matrix()


def empty(sha):
    return {"schema": SCHEMA, "revision": sha, "blocked": {}, "runs": []}


def worksheet(cell):
    spec = CELLS[cell]
    row = dict(cell=cell, attempt=None, utc_date=None, source="synthetic",
               packages=dict.fromkeys(spec["targets"]), prerequisites=dict.fromkeys(PREREQS, False))
    if spec["worksheet"]:
        row["lan"] = None
    else:
        row["checks"] = dict.fromkeys(spec["checks"], "skip")
    if spec["metrics"]:
        row["metrics"] = dict.fromkeys(spec["metrics"], "skip")
    return row


def hex_id(value, size):
    lan.require(type(value) is str and re.fullmatch(f"[0-9a-f]{{{size}}}", value)
                and value != "0" * size)


def fixture_digest(name):
    # Reject network/device syntax before filesystem access. Use stationary local fixtures.
    win = PureWindowsPath(name)
    lan.require(not name.replace("/", "\\").startswith("\\\\") and ":" not in name[len(win.drive):])
    path = Path(name).absolute()
    for part in reversed(path.parents):
        info = part.lstat()
        lan.require(stat.S_ISDIR(info.st_mode) and not getattr(info, "st_file_attributes", 0)
                    & stat.FILE_ATTRIBUTE_REPARSE_POINT)
    info = path.lstat()
    lan.require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= FIXTURE_LIMIT
                and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT)
    with path.open("rb") as stream:
        data = stream.read(FIXTURE_LIMIT + 1)
    after = path.lstat()
    lan.require(len(data) == info.st_size == after.st_size and info.st_mtime_ns == after.st_mtime_ns
                and (info.st_dev, info.st_ino) == (after.st_dev, after.st_ino))
    return hashlib.sha256(data).hexdigest()


def fingerprint(revision, target, archive, executable):
    hex_id(revision, 40)
    lan.require(target in PLATFORMS)
    platform, architecture = PLATFORMS[target]
    outer, inner = fixture_digest(archive), fixture_digest(executable)
    lan.require(outer != inner)
    return dict(source="fixture", target=target, platform=platform, architecture=architecture,
                revision=revision, archive_sha256=outer, executable_sha256=inner, clean_setup=False)


def validate_digests(pair):
    for field in DIGESTS:
        hex_id(pair[field], 64)
    lan.require(pair[DIGESTS[0]] != pair[DIGESTS[1]])


def package_status(row, revision, reviewed):
    if "provenance" not in row:
        return "MISSING"
    proof = row["provenance"]
    lan.exact_keys(proof, ("source", "target", "platform", "architecture", "revision",
                           "clean_setup", *DIGESTS))
    target = CELLS[row["cell"]]["targets"][0]
    lan.require(proof["revision"] == revision and proof["target"] == target)
    lan.require((proof["platform"], proof["architecture"]) == PLATFORMS[target])
    lan.require(type(proof["clean_setup"]) is bool)
    validate_digests(proof)
    lan.require(proof["archive_sha256"] == row["packages"][target])
    if proof["source"] == "fixture":
        lan.require(not proof["clean_setup"])
        return "PRACTICE"
    lan.require(proof["source"] == "genuine_native" and row["source"] == "native")
    if target not in reviewed:
        return "UNREVIEWED"
    if any(proof[k] != reviewed[target][k] for k in DIGESTS):
        return "MISMATCH"
    if not proof["clean_setup"] or not all(row["prerequisites"].values()) or row["checks"]["cleanup"] != "pass":
        return "INCOMPLETE"
    return "PASS"


def evaluate(row, packages, worksheets):
    lan.require(type(row) is dict and row.get("cell") in CELLS)
    cell = row["cell"]
    spec = CELLS[cell]
    fields = worksheet(cell)
    if spec["source"] == "native" and "provenance" in row:
        fields["provenance"] = None
    lan.exact_keys(row, fields)
    lan.require(type(row["attempt"]) is int and 1 <= row["attempt"] <= 999999)
    stamp = row["utc_date"]
    lan.require(type(stamp) is str and date.fromisoformat(stamp).isoformat() == stamp)
    source = row["source"]
    lan.require(source in (*PRACTICE, spec["source"]))
    practice = source in PRACTICE
    lan.exact_keys(row["packages"], spec["targets"])
    for target, sha in row["packages"].items():
        hex_id(sha, 64)
        if not practice:
            lan.require(packages.setdefault(target, sha) == sha)
    flags = row["prerequisites"]
    lan.exact_keys(flags, PREREQS)
    lan.require(all(type(v) is bool for v in flags.values()))
    gaps = [k for k in PREREQS if not flags[k]]
    failed = False
    if spec["worksheet"]:
        record = row["lan"]
        lan.validate(record)
        lan.require(record["source"] == ("synthetic" if practice else "physical"))
        key = json.dumps(record, sort_keys=True, separators=(",", ":"))
        lan.require(len(key) <= lan.LIMIT)
        if not practice:
            # An unbound LAN record cannot be credited to multiple pairings.
            lan.require(key not in worksheets)
            worksheets.add(key)
        summary = lan.summarize(record)
        if summary["result"] != "PASS":
            gaps.append("lan_incomplete")
        failed = ("fail" in summary["checks_not_passed"].values()
                  or bool(summary["setup"]["failed"])
                  or (summary["setup"]["completed"] == lan.SETUPS
                      and not summary["ten_setups_median_under_60"])
                  or any(summary[k] == "fail" for k in lan.TIMINGS)
                  or (all(type(summary[k]) is int for k in lan.TIMINGS)
                      and not summary["recovery_timings_within_limits"]))
    else:
        marks = row["checks"]
        lan.exact_keys(marks, spec["checks"])
        lan.require(all(v in ("pass", "fail", "skip") for v in marks.values()))
        gaps.extend(k for k in spec["checks"] if marks[k] != "pass")
        failed = "fail" in marks.values()
    if spec["metrics"]:
        metrics = row["metrics"]
        lan.exact_keys(metrics, UX_METRICS)
        for key, low, high in (("first_task_s", 1, 3600), ("corrections", 0, 100)):
            value = metrics[key]
            lan.require(value in ("fail", "skip") or (type(value) is int and low <= value <= high))
            if type(value) is not int:
                gaps.append(key)
                failed |= value == "fail"
    if practice:
        return "PRACTICE", []
    if failed:
        return "FAILED", gaps
    return ("INCOMPLETE" if gaps else "PASS"), gaps


def validate(ledger, sha):
    hex_id(sha, 40)
    fields = empty(sha)
    if type(ledger) is dict and "reviewed_packages" in ledger:
        fields["reviewed_packages"] = {}
    lan.exact_keys(ledger, fields)
    lan.require(ledger["schema"] == SCHEMA and ledger["revision"] == sha)
    reviewed = ledger.get("reviewed_packages", {})
    lan.require(type(reviewed) is dict and reviewed.keys() <= TARGETS.keys())
    for pair in reviewed.values():
        lan.exact_keys(pair, DIGESTS)
        validate_digests(pair)
    native = {cell: set() for cell, spec in CELLS.items() if spec["source"] == "native"}
    blocked, runs = ledger["blocked"], ledger["runs"]
    lan.require(type(blocked) is dict and type(runs) is list and len(runs) <= 256)
    states = {cell: {"status": "MISSING", "gaps": []} for cell in CELLS}
    for cell, reason in blocked.items():
        lan.require(cell in CELLS and reason in BLOCKERS)
        states[cell] = {"status": "BLOCKED", "gaps": [reason]}
    attempts, packages, worksheets = set(), {}, set()
    for row in runs:
        status, gaps = evaluate(row, packages, worksheets)
        lan.require(row["attempt"] not in attempts)
        attempts.add(row["attempt"])
        cell = row["cell"]
        previous = states[cell]
        if cell in native:
            evidence = package_status(row, sha, reviewed)
            if status != "PRACTICE":
                native[cell].add(evidence)
        if status == "PRACTICE":
            if previous["status"] == "MISSING":
                previous["status"] = status
            continue
        lan.require(cell not in blocked)
        # Conservative union: a retry cannot erase adverse or missing observations.
        if previous["status"] in ("FAILED", "INCOMPLETE") and status != "FAILED":
            status = previous["status"]
        states[cell] = {"status": status, "gaps": sorted(set(previous["gaps"] + gaps))}
    passed = sum(s["status"] == "PASS" for s in states.values())
    package_cells = {}
    for cell, results in native.items():
        # A later success cannot conceal an earlier mismatch or absent provenance.
        issues = sorted(results - {"PASS"})
        package_cells[cell] = issues or (["PASS"] if results else ["MISSING"])
    qualified = sum(result == ["PASS"] for result in package_cells.values())
    return {"result": "PASS" if passed == len(states) else "INCOMPLETE",
            "package_status": {"result": "PASS" if qualified == len(native) else "INCOMPLETE",
                               "qualified_cells": qualified, "required_cells": len(native),
                               "cells": package_cells},
            "scope": "operator reports only; no release or journey verdict",
            "passed_cells": passed, "required_cells": len(states), "cells": states}


def main(args):
    try:
        if args == ["--help"]:
            print(USAGE)
            return 0
        if args == ["matrix"]:
            output = {"targets": TARGETS, "cells": CELLS}
        elif len(args) == 2 and args[0] == "row" and args[1] in CELLS:
            output = worksheet(args[1])
        elif len(args) == 5 and args[0] == "hash-fixture":
            output = fingerprint(*args[1:])
        elif len(args) == 2 and args[0] in ("template", "validate", "validate-packages"):
            hex_id(args[1], 40)
            output = empty(args[1])
            if args[0] != "template":
                raw = sys.stdin.buffer.read(LIMIT + 1)
                lan.require(len(raw) <= LIMIT)
                ledger = json.loads(raw.decode("ascii"), object_pairs_hook=lan.unique_object)
                output = validate(ledger, args[1])
                if args[0] == "validate-packages":
                    output = output["package_status"]
        else:
            raise ValueError
        print(json.dumps(output, indent=2))
        return int(output.get("result") == "INCOMPLETE")
    except (ValueError, TypeError, RecursionError, OSError, KeyboardInterrupt):
        print("Invalid connectivity input. See docs/connectivity-qualification.md.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
