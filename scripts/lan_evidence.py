"""Collect or summarize one operator's physical LAN checklist via standard I/O."""
import json
from statistics import median
import sys


USAGE = """Usage: lan_evidence.py collect synthetic | collect physical | validate
collect: answer the fixed prompts on stdin; stdout is one JSON record.
validate: read one record from stdin; stdout is a JSON summary.
See docs/physical-lan.md. Never enter identifying data or copied room content."""
SCHEMA = "iarsee-lan-1"
SOURCES = ("synthetic", "physical")
CHECKS = (
    "two_devices", "matching_builds", "internet_blocked", "destination_and_pins",
    "mismatch_cancelled", "invitation_expiry", "single_use", "delivery_states",
    "explicit_leave", "app_revocation", "partition", "reconnect", "fresh_grants",
    "protected_queue", "offline_restarts", "lost_ack", "duplicate_suppression",
    "reverse_exchange", "cleanup",
)
TIMINGS = {"disconnect_a_s": 90, "disconnect_b_s": 90, "reconnect_s": 600}
SETUPS = 10
LIMIT = 4096
MISSING = ("fail", "skip")


def require(condition):
    if not condition:
        raise ValueError


def unique_object(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def exact_keys(value, fields):
    require(type(value) is dict and value.keys() == set(fields))


def validate(record):
    exact_keys(record, ("schema", "source", "checks", "setups_s", *TIMINGS))
    require(record["schema"] == SCHEMA and record["source"] in SOURCES)
    exact_keys(record["checks"], CHECKS)
    require(all(v in ("pass", *MISSING) for v in record["checks"].values()))
    attempts = record["setups_s"]
    require(type(attempts) is list and len(attempts) == SETUPS)
    for value in [*attempts, *(record[k] for k in TIMINGS)]:
        # bool is an int subclass. Floats, including NaN, are never measurements.
        require(value in MISSING or (type(value) is int and 1 <= value <= 3600))


def read_record():
    data = sys.stdin.buffer.read(LIMIT + 1)
    require(len(data) <= LIMIT)
    return json.loads(data.decode("ascii"), object_pairs_hook=unique_object)


def answer(label, timed=False):
    options = "1..3600 whole seconds" if timed else "pass"
    print(f"{label} ({options}/fail/skip): ", end="", file=sys.stderr, flush=True)
    raw = sys.stdin.buffer.readline(32)
    require(raw and len(raw) < 32)
    value = raw.removesuffix(b"\n").removesuffix(b"\r").decode("ascii")
    if value in MISSING:
        return value
    if timed:
        require(value.isdigit() and not value.startswith("0") and int(value) <= 3600)
        return int(value)
    require(value == "pass")
    return value


def collect(source):
    print(f"{source} checklist. Use only the listed responses.", file=sys.stderr)
    return {
        "schema": SCHEMA,
        "source": source,
        "checks": {key: answer(key) for key in CHECKS},
        "setups_s": [answer(f"setup {i}", True) for i in range(1, SETUPS + 1)],
        **{key: answer(key, True) for key in TIMINGS},
    }


def summarize(record):
    attempts = record["setups_s"]
    times = sorted(v for v in attempts if type(v) is int)
    stats = {
        "completed": len(times),
        "failed": attempts.count("fail"),
        "skipped": attempts.count("skip"),
        "min_s": min(times, default=None),
        "median_s": median(times) if times else None,
        "p90_s": times[(9 * len(times) - 1) // 10] if times else None,
        "max_s": max(times, default=None),
    }
    target = len(times) == SETUPS and stats["median_s"] < 60
    issues = {k: record["checks"][k] for k in CHECKS if record["checks"][k] != "pass"}
    durations = {k: record[k] for k in TIMINGS}
    physical = record["source"] == "physical"
    timely = all(type(v) is int and v <= TIMINGS[k] for k, v in durations.items())
    complete = physical and target and not issues and timely
    return {
        "source": "operator-reported physical" if physical else "synthetic practice only",
        "result": "PASS" if complete else "INCOMPLETE",
        "checks_not_passed": issues,
        "setup": stats,
        "ten_setups_median_under_60": target,
        "recovery_timings_within_limits": timely,
        **durations,
    }


def main(args):
    if args == ["--help"]:
        print(USAGE)
        return 0
    collecting = len(args) == 2 and args[0] == "collect" and args[1] in SOURCES
    if not collecting and args != ["validate"]:
        print(USAGE, file=sys.stderr)
        return 2
    try:
        record = collect(args[1]) if collecting else read_record()
        validate(record)
    except (ValueError, RecursionError, OSError, KeyboardInterrupt):
        # Never reflect rejected keys, arguments, values or parser diagnostics.
        print("Invalid or interrupted LAN checklist. See docs/physical-lan.md.", file=sys.stderr)
        return 2
    if collecting:
        print(json.dumps(record, separators=(",", ":")))
        return 0
    summary = summarize(record)
    print(json.dumps(summary, indent=2))
    return 0 if summary["result"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
