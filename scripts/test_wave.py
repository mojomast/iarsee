"""Focused checkpoint tests. No builds or desktop interaction."""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("check_wave", ROOT / "scripts/check_wave.py")
wave = importlib.util.module_from_spec(spec)
spec.loader.exec_module(wave)
SHA = "a" * 40


class Planning(unittest.TestCase):
    def test_exact_clean_binding(self):
        good = [str(ROOT), "integration/independence", SHA, ""]
        with patch.object(wave, "git", side_effect=good):
            self.assertFalse(wave.binding(ROOT, "independence", SHA)["dirty"])
        for index, value in [(1, "wave/Platform"), (2, "b" * 40), (3, "?? extra"), (3, " M src")]:
            result = good.copy()
            result[index] = value
            with patch.object(wave, "git", side_effect=result), self.assertRaises(ValueError):
                wave.binding(ROOT, "independence", SHA)
        with self.assertRaises(ValueError):
            wave.binding(ROOT, "independence", SHA[:7])

    def test_consumers_and_shared_inputs(self):
        graph = wave.dependencies(ROOT)
        hit = wave.affected(graph, ["crates/direct/src/lib.rs"])
        self.assertTrue({"crates/direct", "crates/delivery", "crates/native",
                         "experiments/mailbox", "experiments/mls"}.issubset(hit))
        self.assertNotIn("crates/studio", hit)
        self.assertEqual(wave.affected(graph, ["src/main.rs", "sdk/beacon/Cargo.toml"]), [])
        self.assertIsNone(wave.affected(graph, ["scripts/check_wave.py"]))
        self.assertIsNone(wave.affected(graph, ["Cargo.lock"]))

    def test_mandatory_gates_and_targets(self):
        with patch.object(wave, "binding", return_value={"sha": SHA}), \
                patch.object(wave, "git", side_effect=["", "crates/studio/src/lib.rs\0"]), \
                patch.object(wave, "dependencies", return_value={"crates/studio": set()}):
            full = wave.plan(ROOT, "independence", SHA, None)
            focused = wave.plan(ROOT, "renaissance", SHA, "b" * 40)
        self.assertNotEqual(full["target"], focused["target"])
        self.assertEqual(focused["standalone"], ["crates/studio"])
        gates = {g["gate"]: g["argv"] for g in focused["gates"]}
        self.assertTrue({"crates/studio:test", "crates/studio:clippy", "crates/studio:fmt",
                         "renaissance_themes", "candidate_evidence",
                         "permission_journey", "shared_notes"}.issubset(gates))
        self.assertNotIn("standalone", gates)
        for item in (full, focused):
            names = {g["gate"] for g in item["gates"]}
            self.assertTrue({"desktop-fmt", "desktop-clippy", "desktop-test", "beacon",
                             "timeouts", "studio-return", "connectivity",
                             "rooms_walkthrough"}.issubset(names))
            for gate in item["gates"]:
                if gate["gate"] == "desktop-test":
                    self.assertEqual(gate["argv"][-4:],
                                     ["--", "--include-ignored", "--skip", "native_vault::disposable_outbox"])
                else:
                    self.assertNotIn("--include-ignored", gate["argv"])
                if "--ignored" in gate["argv"]:
                    self.assertEqual(gate["gate"], "timeouts")
        self.assertIn("--offline", next(g["argv"] for g in full["gates"] if g["gate"] == "standalone"))

    def test_only_exact_ok_lines(self):
        self.assertEqual(wave.observations(
            "test a::b ... ok\r\ntest c ... ignored\ntest d ... FAILED\ntext test e ... ok\n"), {"b"})

    def test_desktop_requires_sandbox_and_skips_vault(self):
        def missing(log):
            return wave.validate_gate("desktop-test", log, wave.observations(log), True)
        passed = "".join(f"test fixtures::{name} ... ok\n" for name in wave.DESKTOP_TESTS)
        summary = "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 1 filtered out\n"
        self.assertEqual(missing(passed + summary), [wave.SANDBOX])
        complete = passed + f"test fixtures::{wave.SANDBOX} ... ok\n" + summary
        self.assertEqual(missing(complete), [])
        self.assertTrue(missing(complete.replace("0 ignored", "1 ignored")))
        self.assertTrue(missing(complete.replace("1 filtered", "2 filtered")))
        self.assertTrue(missing(complete + f"test fixtures::{wave.VAULT} ... ok\n"))
        self.assertTrue(wave.validate_gate("rust", "rustc 1.100.0 (fixture)", set(), True))
        self.assertFalse(wave.validate_gate("cargo", "cargo 1.101.0 (fixture)", set(), True))

    def test_maps_all_steps(self):
        for name, count in zip(wave.BRANCHES, (27, 21)):
            steps = []
            for key in wave.JOURNEYS[name]:
                ends = list(map(int, key.split("-")))
                steps.extend(range(ends[0], ends[-1] + 1))
            self.assertEqual(steps, list(range(1, count + 1)))


class Execution(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        self.tmp = Path(self.enterContext(tempfile.TemporaryDirectory(dir=target)))
        self.item = dict(name="independence", before={"sha": SHA}, root=str(ROOT),
                         target=str(self.tmp), gates=[])
        self.enterContext(contextlib.redirect_stderr(io.StringIO()))

    def gate(self, name, code):
        self.item["gates"].append(dict(gate=name, status="pending", argv=[*wave.PY, "-c", code]))

    def execute(self, failure=None):
        path = self.tmp / "report.json"
        with patch.object(wave, "binding", side_effect=failure, return_value={"sha": SHA}):
            wave.run(self.item, self.tmp, lambda: wave.save(path, self.item))
        return json.loads(path.read_text(encoding="utf-8"))

    def test_failed_gate_blocks_consumers(self):
        self.gate("producer", "raise SystemExit(9)")
        self.gate("consumer", "pass")
        report = self.execute()
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["gates"][0]["exit"], 9)
        self.assertEqual(report["gates"][1]["status"], "blocked")

    def test_cache_layout_and_branch_configs(self):
        shared = self.tmp / "target"
        tools = shared / "rustup-ci-1.101.0" / "toolchains" / wave.TOOLCHAIN / "bin"
        tools.mkdir(parents=True)
        for tool in ("rustc", "cargo", "cargo-fmt", "cargo-clippy", "rustfmt"):
            (tools / f"{tool}.exe").touch()
        (shared / "debug").mkdir()
        for name, cache, examples, units in (
            ("independence", "ci-1101-mailbox", "sdk/release/examples", 17),
            ("renaissance", "rn-only-1101", "rn-check/debug/examples", 19),
        ):
            (shared / cache / "debug").mkdir(parents=True)
            (shared / examples).mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "cached example"):
                wave.local_layout(shared, name)
            for exe in ("poll.exe", "spark.exe"):
                (shared / examples / exe).write_bytes(b"fixture")
            with patch.object(wave, "git", return_value=str(self.tmp / ".git")), \
                    patch.object(wave, "binding", return_value={"sha": SHA}):
                item = wave.plan(ROOT, name, SHA, None, True)
            self.assertEqual(item["target"], str(shared / cache))
            self.assertEqual(item["desktop_target"], str(shared))
            env = item["env"]
            self.assertEqual(env["TEMP"], str(shared))
            self.assertEqual(env["TMP"], str(shared))
            self.assertEqual(env["RUSTUP_HOME"], str(shared / "rustup-ci-1.101.0"))
            self.assertEqual(env["IARSEE_NATIVE_TEST_DIR"], str(shared / examples))
            gates = {gate["gate"]: gate["argv"] for gate in item["gates"]}
            self.assertNotIn("sdk-examples", gates)
            self.assertEqual(gates["standalone"][-1], item["target"])
            for label in ("desktop-test", "desktop-clippy"):
                expected = ("iarsee-studio", "iarsee-native", "iarsee-room-core",
                            "iarsee-sdk", "iarsee-workspaces")
                self.assertEqual(gates[label].count("--config"), len(expected))
                for package in expected:
                    self.assertIn(f"profile.dev.package.{package}.codegen-units={units}", gates[label])
            self.assertNotIn("--config", gates["studio-build"])

        output = io.StringIO()
        args = ["check_wave.py", "--local-cache", "--independence", str(ROOT), SHA,
                "--renaissance", str(ROOT), "b" * 40]
        with patch.object(sys, "argv", args), contextlib.redirect_stdout(output), \
                patch.object(wave, "git", return_value=str(self.tmp / ".git")), \
                patch.object(wave, "binding", return_value={"dirty": False}), \
                patch.object(wave, "run") as execute:
            self.assertEqual(wave.main(), 0)
            execute.assert_not_called()
        report = json.loads(output.getvalue())
        self.assertTrue(report["dry_run"])
        self.assertEqual([item["codegen_units"] for item in report["local"]], [17, 19])

    def test_target_switch_is_scoped_to_desktop(self):
        self.item["desktop_target"] = str(self.tmp / "shared")
        for label in ("standalone", "desktop-clippy", "studio-build"):
            self.gate(label, "import os; print(os.environ['CARGO_TARGET_DIR'])")
        report = self.execute()
        self.assertEqual(report["status"], "passed")
        self.assertEqual([Path(g["log"]).read_text().strip() for g in report["gates"]],
                         [str(self.tmp), str(self.tmp / "shared"), str(self.tmp)])

    def test_empty_selection_is_not_success(self):
        self.gate("timeouts", "print('running 0 tests')")
        report = self.execute()
        self.assertEqual(report["status"], "failed")
        self.assertCountEqual(report["gates"][0]["missing"], wave.TIMEOUTS)

    def test_drift_invalidates_success(self):
        self.gate("one", "pass")
        report = self.execute([{}, ValueError("dirty")])
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["error"], "dirty")

    def test_scoped_observation_and_digest(self):
        self.gate("fixture", "print('test demo::two_process_room ... ok')")
        report = self.execute()
        self.assertEqual(report["status"], "passed")
        gate = report["gates"][0]
        self.assertEqual(gate["sha256"], wave.hashlib.sha256(Path(gate["log"]).read_bytes()).hexdigest())
        probes = report["component_observations_by_step"]
        self.assertEqual(probes["4-5"]["two_process_room"], 0)
        self.assertIsNone(probes["6-7"]["studio_return"])

    def test_declined_execution_stops_handoff(self):
        def respond(argv, cwd, **kwargs):
            if argv[1] == "build":
                (cwd / "poll.json").write_bytes(b"{}")
                return subprocess.CompletedProcess(argv, 0, "Start time?")
            return subprocess.CompletedProcess(argv, 0, "No session run.\nLocal synthetic run:")
        with patch.object(wave.subprocess, "run", side_effect=respond), self.assertRaisesRegex(
                ValueError, "declined project ran"):
            wave.studio_return("fixture", self.tmp)

    def test_return_uses_separate_directories_and_new_identity(self):
        original = {"id": "first", "lineage": ["initial"]}
        copy = {"id": "second", "parent": {"id": "first"}, "title": "Return poll",
                "lineage": ["initial", "remix"]}
        calls = []

        def respond(argv, cwd, input, **kwargs):
            calls.append((cwd.name, argv[1]))
            if argv[1] == "build":
                (cwd / argv[2]).write_text(json.dumps(original))
                text = "Start time?"
            elif argv[1] == "edit":
                self.assertEqual(json.loads((cwd / argv[2]).read_text()), original)
                (cwd / argv[3]).write_text(json.dumps(copy))
                text = "Return poll"
            elif input == "no\n":
                text = "No session run."
            else:
                self.assertEqual(json.loads((cwd / argv[2]).read_text()), copy)
                self.assertEqual(input, "yes\n")
                text = "Early: 1, Late: 1"
            return subprocess.CompletedProcess(argv, 0, text)

        with patch.object(wave.subprocess, "run", side_effect=respond), \
                contextlib.redirect_stdout(io.StringIO()):
            wave.studio_return("fixture", self.tmp)
        self.assertEqual(calls, [("author", "build"), ("guest", "receive"),
                                 ("guest", "edit"), ("author", "receive")])

    def test_exclusion(self):
        with wave.exclusive(self.tmp), self.assertRaises(OSError):
            with wave.exclusive(self.tmp):
                self.fail("overlapping runner")
        with wave.exclusive(self.tmp):
            pass


if __name__ == "__main__":
    unittest.main()
