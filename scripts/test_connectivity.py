"""Invented worksheet inputs only. No profile, product, network or hardware access."""
import json
from pathlib import Path
import subprocess
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_connectivity as qa


SHA = "a" * 40
UX = "C32-ux:W"
PAIR = "C32-lan:W-LX"


def fixture(cell, attempt=1, practice=True):
    # Operator branches are exercised only in memory with invented values.
    spec = qa.CELLS[cell]
    row = qa.worksheet(cell)
    row.update(utc_date="2026-01-01", attempt=attempt, packages=dict.fromkeys(spec["targets"], "b"*64),
               prerequisites=dict.fromkeys(qa.PREREQS, True))
    if not practice:
        row["source"] = spec["source"]
    if spec["worksheet"]:
        row["lan"] = dict(schema=qa.lan.SCHEMA, source="synthetic" if practice else "physical",
                          checks=dict.fromkeys(qa.lan.CHECKS, "pass"),
                          setups_s=[30] * qa.lan.SETUPS, disconnect_a_s=attempt,
                          disconnect_b_s=20, reconnect_s=30)
    else:
        row["checks"] = dict.fromkeys(spec["checks"], "pass")
    if spec["metrics"]:
        row["metrics"] = {"first_task_s": 30, "corrections": 0}
    return row


def ledger(*rows):
    return dict(qa.empty(SHA), runs=list(rows))


def invoke(*args, data=b""):
    return subprocess.run([sys.executable, "-I", "-S", "-B", qa.__file__, *args],
                          input=data, capture_output=True, timeout=10)


class Connectivity(unittest.TestCase):
    def test_cli_matrix_and_empty_template(self):
        matrix = json.loads(invoke("matrix").stdout)
        self.assertEqual(len(matrix["cells"]), 25)
        self.assertEqual({len(c["targets"]) for c in matrix["cells"].values()}, {1, 2, 3})
        self.assertEqual({c.split("-")[0] for c in matrix["cells"]}, {f"C{i}" for i in range(27, 35)})
        self.assertEqual(json.loads(invoke("row", UX).stdout), qa.worksheet(UX))
        result = invoke("validate", SHA, data=invoke("template", SHA).stdout)
        self.assertEqual(result.returncode, 1)
        summary = json.loads(result.stdout)
        self.assertEqual(summary["passed_cells"], 0)
        self.assertEqual({v["status"] for v in summary["cells"].values()}, {"MISSING"})

    def test_no_practice_credit(self):
        rows = [fixture(c, n) for n, c in enumerate(qa.CELLS, 1)]
        for n, row in enumerate(rows):
            row["source"] = qa.PRACTICE[n % len(qa.PRACTICE)]
        result = qa.validate(ledger(*rows), SHA)
        self.assertEqual(result["passed_cells"], 0)
        self.assertEqual({v["status"] for v in result["cells"].values()}, {"PRACTICE"})

    def test_coverage_is_unique_and_conservative(self):
        rows = [fixture(c, n, False) for n, c in enumerate(qa.CELLS, 1)]
        self.assertEqual(qa.validate(ledger(*rows), SHA)["result"], "PASS")
        repeat = fixture(UX, 101, False)
        self.assertEqual(qa.validate(ledger(*rows, repeat), SHA)["passed_cells"], len(rows))
        repeat["checks"]["picker_cancel"] = "fail"
        for runs in (ledger(*rows, repeat), ledger(repeat, *rows)):
            summary = qa.validate(runs, SHA)
            self.assertEqual(summary["passed_cells"], len(rows)-1)
            self.assertEqual(summary["cells"][UX]["status"], "FAILED")

    def test_blocked_skipped_and_unconfirmed(self):
        row = fixture(UX, practice=False)
        row["prerequisites"]["consent"] = False
        row["checks"]["cleanup"] = "skip"
        row["metrics"]["first_task_s"] = "skip"
        doc = ledger(row)
        doc["blocked"] = {PAIR: "equipment"}
        cells = qa.validate(doc, SHA)["cells"]
        self.assertEqual(cells[PAIR]["status"], "BLOCKED")
        self.assertEqual(cells[UX]["status"], "INCOMPLETE")
        self.assertCountEqual(cells[UX]["gaps"], ("consent", "cleanup", "first_task_s"))
        doc["blocked"][UX] = "consent"
        with self.assertRaises(ValueError):
            qa.validate(doc, SHA)

    def test_lan_uses_existing_verdict_once(self):
        row = fixture(PAIR, practice=False)
        self.assertEqual(qa.validate(ledger(row), SHA)["passed_cells"], 1)
        row["lan"]["setups_s"] = [60] * qa.lan.SETUPS
        self.assertEqual(qa.validate(ledger(row), SHA)["cells"][PAIR]["status"], "FAILED")
        row["lan"]["source"] = "synthetic"
        with self.assertRaises(ValueError):
            qa.validate(ledger(row), SHA)
        copy = fixture("C32-lan:W-MA", 2, False)
        other = fixture(PAIR, practice=False)
        copy["lan"] = other["lan"]
        with self.assertRaises(ValueError):
            qa.validate(ledger(copy, other), SHA)

    def test_reject_wrong_binding_duplicate_and_bad_types(self):
        row = fixture(UX, practice=False)
        other = fixture("C29-storage:W", 2, False)
        other["packages"]["W"] = "c"*64
        for doc in (dict(ledger(), revision="b"*40), ledger(row, row), ledger(row, other),
                    ledger(dict(row, source="physical")), ledger(dict(row, packages={})),
                    ledger(dict(row, attempt=True)), ledger(dict(row, utc_date="2026-02-29")),
                    ledger(dict(row, checks={})), ledger(dict(row, metrics=dict(row["metrics"], corrections=False))),
                    ledger(dict(row, prerequisites=dict(row["prerequisites"], consent=1)))):
            with self.assertRaises(ValueError):
                qa.validate(doc, SHA)

    def test_privacy_rejects_without_reflection(self):
        row = fixture(UX)
        row["checks"]["keyboard_only"] = "PRIVATE"
        good = json.dumps(ledger(fixture(UX))).encode()
        duplicate = good.replace(b'"keyboard_only":', b'"keyboard_only":"PRIVATE","keyboard_only":')
        for data in (json.dumps(ledger(row)).encode(), duplicate,
                     b'{"cell":"PRIVATE"}', b"PRIVATE\xff", b"["*2000, good + b" "*qa.LIMIT):
            result = invoke("validate", SHA, data=data)
            self.assertEqual(result.returncode, 2)
            self.assertEqual(result.stdout, b"")
            self.assertNotIn(b"PRIVATE", result.stderr)
            self.assertNotIn(b"Traceback", result.stderr)
        self.assertNotIn(b"PRIVATE", invoke("row", "PRIVATE").stderr)
        valid = invoke("validate", SHA, data=good)
        self.assertEqual(valid.returncode, 1)
        self.assertNotIn(b"b"*64, valid.stdout)


if __name__ == "__main__":
    unittest.main()
