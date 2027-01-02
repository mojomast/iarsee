"""Synthetic CLI tests only. Even the physical-branch inputs are invented in memory."""
import json
from pathlib import Path
import subprocess
import sys
import unittest


COMMAND = [sys.executable, "-I", "-S", "-B", str(Path(__file__).with_name("lan_evidence.py"))]
CHECKS = """two_devices matching_builds internet_blocked destination_and_pins
mismatch_cancelled invitation_expiry single_use delivery_states explicit_leave
app_revocation partition reconnect fresh_grants protected_queue offline_restarts
lost_ack duplicate_suppression reverse_exchange cleanup""".split()
TIMES = [60, 30, 10, 70, 80, 40, 50, 20, 90, 100]


def fixture():
    return {
        "schema": "iarsee-lan-1",
        "source": "synthetic",
        "checks": dict.fromkeys(CHECKS, "pass"),
        "setups_s": TIMES.copy(),
        "disconnect_a_s": 25,
        "disconnect_b_s": 24,
        "reconnect_s": 46,
    }


def invoke(*args, data=b""):
    return subprocess.run(COMMAND + list(args), input=data, capture_output=True, timeout=10)


def encode(value):
    return json.dumps(value).encode("ascii")


class EvidenceTests(unittest.TestCase):
    def summary(self, record, expected=1):
        result = invoke("validate", data=encode(record))
        self.assertEqual(result.returncode, expected, result.stderr)
        self.assertFalse(result.stderr)
        return json.loads(result.stdout)

    def rejected(self, *args, data=b""):
        result = invoke(*args, data=data)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertNotIn(b"PRIVATE", result.stderr)
        self.assertNotIn(b"Traceback", result.stderr)

    def test_synthetic_round_trip_cannot_pass(self):
        answers = ["pass"] * len(CHECKS) + [str(s) for s in TIMES] + ["25", "24", "46"]
        result = invoke("collect", "synthetic", data="\r\n".join(answers).encode())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), fixture())
        summary = self.summary(json.loads(result.stdout))
        self.assertEqual(summary["source"], "synthetic practice only")
        self.assertEqual(summary["result"], "INCOMPLETE")
        self.assertTrue(summary["ten_setups_median_under_60"])
        self.assertEqual(summary["setup"], {
            "completed": 10, "failed": 0, "skipped": 0, "min_s": 10,
            "median_s": 55, "p90_s": 90, "max_s": 100,
        })

    def test_operator_branch_strict_median_boundary(self):
        sample = fixture()
        sample["source"] = "physical"
        sample["setups_s"] = [59] * 5 + [60] * 5
        summary = self.summary(sample, expected=0)
        self.assertEqual(summary["source"], "operator-reported physical")
        self.assertEqual(summary["result"], "PASS")
        self.assertEqual(summary["setup"]["median_s"], 59.5)
        sample["setups_s"][0] = 60
        self.assertFalse(self.summary(sample)["ten_setups_median_under_60"])

    def test_recovery_cutoffs_cannot_be_overridden_by_check_marks(self):
        sample = fixture()
        sample["source"] = "physical"
        for key, seconds in (("disconnect_a_s", 91), ("disconnect_b_s", 91), ("reconnect_s", 601)):
            summary = self.summary({**sample, key: seconds})
            self.assertFalse(summary["recovery_timings_within_limits"])

    def test_unobserved_receipt_and_failed_isolation_block_pass(self):
        sample = fixture()
        sample["source"] = "physical"
        for key, outcome in (("lost_ack", "skip"), ("internet_blocked", "fail")):
            sample["checks"][key] = outcome
            self.assertEqual(self.summary(sample)["checks_not_passed"], {key: outcome})
            sample["checks"][key] = "pass"
        sample["disconnect_a_s"] = "skip"
        self.assertEqual(self.summary(sample)["result"], "INCOMPLETE")

    def test_incomplete_attempts_are_counted_even_if_median_is_fast(self):
        sample = fixture()
        sample["source"] = "physical"
        sample["setups_s"] = [1, "fail"] + ["skip"] * 8
        summary = self.summary(sample)
        self.assertFalse(summary["ten_setups_median_under_60"])
        stats = summary["setup"]
        self.assertEqual((stats["completed"], stats["failed"], stats["skipped"]), (1, 1, 8))
        sample["setups_s"] = ["skip"] * 10
        self.assertIsNone(self.summary(sample)["setup"]["median_s"])

    def test_schema_and_types_are_closed(self):
        sample = fixture()
        checks = sample["checks"]
        for patch in (
            {"schema": "iarsee-lan-2"}, {"source": "PRIVATE"}, {"PRIVATE": 1},
            {"checks": {**checks, "PRIVATE": "pass"}}, {"checks": {}},
            {"checks": {**checks, "reconnect": True}}, {"checks": []},
            {"setups_s": TIMES[:9]}, {"setups_s": TIMES + [1]}, {"setups_s": "1234567890"},
            {"reconnect_s": 0}, {"disconnect_b_s": 3601}, {"disconnect_a_s": "PRIVATE"},
        ):
            self.rejected("validate", data=encode({**sample, **patch}))
        for value in (True, False, None, -1, 1.0, float("nan"), float("inf"), "1", {}, []):
            sample["setups_s"][0] = value
            self.rejected("validate", data=encode(sample))

    def test_invalid_json_duplicate_keys_and_resource_limits(self):
        raw = encode(fixture())
        for data in (
            b"", b"\xffPRIVATE", b"[]", raw + raw, raw + b" " * 4096, b"[" * 2000,
            b'{"source":"physical",' + raw[1:],
            raw.replace(b'"checks": {', b'"checks": {"lost_ack":"fail",'),
        ):
            self.rejected("validate", data=data)

    def test_no_path_arguments_or_input_echo(self):
        self.rejected("validate", "PRIVATE")
        self.rejected("collect", "PRIVATE")
        self.rejected("collect", "synthetic", data=b"pass\nPRIVATE\n")
        self.rejected("collect", "synthetic", data=b"pass\n" * len(CHECKS) + b"PRIVATE\n")
        self.rejected("collect", "synthetic", data=b"pass\n")


if __name__ == "__main__":
    unittest.main()
