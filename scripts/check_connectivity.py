"""Offline C27–C34 operator worksheets. No discovery, application launch or file arguments."""
from datetime import date
import json
from pathlib import Path
import re
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import lan_evidence as lan


USAGE = """check_connectivity.py matrix | template FULL_SHA | row CELL | validate FULL_SHA
validate reads one bounded ASCII JSON ledger on stdin. See docs/connectivity-qualification.md."""
SCHEMA = "iarsee-connectivity-1"
LIMIT = 256 * 1024
TARGETS = {
    "W": "Windows x64", "LX": "Linux x64 X11", "LW": "Linux x64 Wayland",
    "MI": "macOS Intel", "MA": "macOS Apple silicon",
}
PAIRS = ("W-LX", "W-MA", "LW-MI")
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


def evaluate(row, packages, worksheets):
    lan.require(type(row) is dict and row.get("cell") in CELLS)
    cell = row["cell"]
    spec = CELLS[cell]
    lan.exact_keys(row, worksheet(cell))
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
    lan.exact_keys(ledger, empty(sha))
    lan.require(ledger["schema"] == SCHEMA and ledger["revision"] == sha)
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
    return {"result": "PASS" if passed == len(states) else "INCOMPLETE",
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
        elif len(args) == 2 and args[0] in ("template", "validate"):
            hex_id(args[1], 40)
            output = empty(args[1])
            if args[0] == "validate":
                raw = sys.stdin.buffer.read(LIMIT + 1)
                lan.require(len(raw) <= LIMIT)
                ledger = json.loads(raw.decode("ascii"), object_pairs_hook=lan.unique_object)
                output = validate(ledger, args[1])
        else:
            raise ValueError
        print(json.dumps(output, indent=2))
        return int(output.get("result") == "INCOMPLETE")
    except (ValueError, TypeError, RecursionError, OSError, KeyboardInterrupt):
        print("Invalid connectivity input. See docs/connectivity-qualification.md.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
