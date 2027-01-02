"""Exercise SDK staging and the customized starter without invoking Cargo."""

from pathlib import Path
import runpy
import stat
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo


SCRIPT = Path(__file__).resolve().with_name("check_packaged_sdk.py")
checker = runpy.run_path(str(SCRIPT))
stage = checker["stage"]

# Independent of the checker's allowlist so dropping a shipped file fails the test.
INVENTORY = {
    "Cargo.toml", "Cargo.lock", "README.md", "QUICKSTART.md", "poll.toml", "spark.toml",
    "src/lib.rs", "src/shared.rs", "src/shared/checklist.rs", "src/shared/pixel_board.rs",
    "src/shared/poll.rs", "src/shared/sequencer.rs",
    "src/host.rs", "src/host/tests.rs",
    "src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs",
    "examples/shared_decisions.rs", "examples/lifecycle_review.rs",
    "examples/permission_journey.rs", "examples/shared_notes.rs",
    "examples/poll.rs", "examples/spark.rs", "examples/shared_poll.rs",
    "examples/shared_sequencer.rs", "examples/shared_dashboard.rs",
    "tests/shared.rs", "tests/checkpoints.rs",
    "spark/LICENSE.md", "spark/README.md",
    "beacon/Cargo.toml", "beacon/Cargo.lock", "beacon/README.md", "beacon/LICENSE",
    "beacon/THIRD_PARTY_NOTICES.md", "beacon/DEPENDENCY_LICENSES.txt",
    "beacon/plugin.toml", "beacon/src/main.rs", "beacon/src/relay.rs", "beacon/src/wire.rs",
}


class PackagedSdkTests(unittest.TestCase):
    def setUp(self):
        self.run_process = self.enterContext(
            patch("subprocess.run", side_effect=AssertionError("unexpected subprocess")))
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=SCRIPT.parents[1])))
        self.destination = self.root / "cold" / "sdk"
        self.files = {name: f"fixture: {name}\n".encode() for name in INVENTORY}

    def archive(self):
        path = self.root / "product.zip"
        with ZipFile(path, "w") as archive:
            archive.writestr("product/README.md", b"outside the SDK")
            archive.writestr("product/iarsee.exe", b"unrelated")
            for name, content in self.files.items():
                archive.writestr(f"product/sdk/{name}", content)
        return path

    def directory(self):
        sdk = self.root / "product" / "sdk"
        for name, content in self.files.items():
            path = sdk / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
        return sdk

    def assert_cold_copy(self, product):
        self.assertFalse(self.destination.exists())
        stage(product, self.destination)
        actual = {
            path.relative_to(self.destination.parent).as_posix(): path.read_bytes()
            for path in self.destination.parent.rglob("*") if path.is_file()
        }
        self.assertEqual(actual, {f"sdk/{name}": data for name, data in self.files.items()})

    def test_zip_stages_only_the_sdk(self):
        self.assert_cold_copy(self.archive())

    def prepare_starter(self):
        self.files["examples/shared_poll.rs"] = b"use iarsee_sdk::shared::poll::{Choice, Poll};\n"
        self.files["src/shared/poll.rs"] = (
            b"use super::{Error, Participant, SharedApp};\n"
            b'const PACKAGE: &str = "meeting-poll-v1";\n'
        )
        stage(self.archive(), self.destination)
        self.starter = self.destination.parent / "meeting-demo"
        self.target = self.root / "build outputs"
        self.test_output = "Fresh withdrawal accepted at revision 5: morning 1, afternoon 1\n"
        self.run_output = (
            "Alice, Bob and Charlie converged: morning 1, afternoon 2\n"
            "Charlie's old withdrawal was rejected during revocation and after regrant\n"
        ) + self.test_output
        self.run_process.side_effect = self.fake_cargo
        self.enterContext(patch("builtins.print"))

    def fake_cargo(self, command, *, cwd, env, **kwargs):
        self.assertEqual(command[0], "cargo")
        self.assertIn("--offline", command)
        self.assertEqual(env["CARGO_NET_OFFLINE"], "true")
        self.assertEqual(env["RUSTUP_AUTO_INSTALL"], "0")
        verb = command[1]
        output = None
        if verb == "new":
            self.assertEqual(cwd, self.starter.parent)
            self.assertEqual(command[-3:], ["--vcs", "none", self.starter.name])
            (self.starter / "src").mkdir(parents=True)
            (self.starter / "Cargo.toml").write_text("[dependencies]\n", encoding="utf-8")
        elif verb == "generate-lockfile":
            self.assertEqual(cwd, self.starter)
            with (cwd / "Cargo.lock").open("x", encoding="utf-8") as lock:
                lock.write("starter lock")
        else:
            self.assertIn(verb, ("test", "run"))
            self.assertIn("--locked", command)
            self.assertIn("-j1", command)
            self.assertEqual(command[command.index("--manifest-path") + 1], str(cwd / "Cargo.toml"))
            if cwd == self.starter:
                self.assertEqual(env["CARGO_TARGET_DIR"], str(self.target / "starter"))
                self.assertEqual((cwd / "Cargo.lock").read_bytes(), b"starter lock")
                if verb == "test":
                    self.assertIn("replay_and_regrant", command)
                    self.assertIn("--nocapture", command)
                    output = self.test_output
                else:
                    output = self.run_output
            else:
                self.assertEqual(cwd, self.destination)
                self.assertEqual(env["CARGO_TARGET_DIR"], str(self.target))
        return subprocess.CompletedProcess(command, 0, stdout=output)

    def test_starter_uses_local_model_and_leaves_sdk_intact(self):
        self.prepare_starter()
        checker["check"](self.destination, self.target)
        commands = [call.args[0] for call in self.run_process.call_args_list]
        self.assertEqual([cmd[1] for cmd in commands],
                         ["test", *["run"] * 8, "new", "generate-lockfile", "test", "run"])
        self.assertIn("--all-targets", commands[0])
        self.assertEqual([cmd[-2:] for cmd in commands[1:-4]], [
            ["--example", "shared_poll"],
            ["--example", "shared_sequencer"],
            ["--example", "shared_dashboard"],
            ["--example", "shared_boards"],
            ["--example", "shared_decisions"],
            ["--example", "lifecycle_review"],
            ["--example", "permission_journey"],
            ["--example", "shared_notes"],
        ])
        self.assertIn(b'iarsee-sdk = { path = "../sdk" }', (self.starter / "Cargo.toml").read_bytes())
        self.assertEqual((self.starter / "src/main.rs").read_text(encoding="utf-8"),
                         "mod poll;\nuse poll::{Choice, Poll};\n")
        self.assertEqual((self.starter / "src/poll.rs").read_text(encoding="utf-8"),
                         "use iarsee_sdk::shared::{Error, Participant, SharedApp};\n"
                         'const PACKAGE: &str = "my-meeting-demo/1";\n')
        self.assertEqual({path.relative_to(self.destination).as_posix(): path.read_bytes()
                          for path in self.destination.rglob("*") if path.is_file()}, self.files)

    def test_starter_rejects_ambiguous_model_edit(self):
        self.prepare_starter()
        with (self.destination / "src/shared/poll.rs").open("a", encoding="utf-8") as model:
            model.write('const OTHER: &str = "meeting-poll-v1";\n')
        with self.assertRaisesRegex(ValueError, "Expected exactly one"):
            checker["check"](self.destination, self.target)

    def test_starter_rejects_zero_matching_tests(self):
        self.prepare_starter()
        self.test_output = "test result: ok. 0 passed; 0 failed\n"
        with self.assertRaisesRegex(ValueError, "replay_and_regrant"):
            checker["check"](self.destination, self.target)

    def test_starter_rejects_incorrect_final_tally(self):
        self.prepare_starter()
        self.run_output = self.run_output.replace("revision 5: morning 1", "revision 5: morning 0")
        with self.assertRaisesRegex(ValueError, "Unexpected customized starter output"):
            checker["check"](self.destination, self.target)

    def test_directory_excludes_local_cargo_outputs(self):
        sdk = self.directory()
        for target in (sdk / "target", sdk / "beacon" / "target"):
            target.mkdir()
            (target / "stale").write_bytes(b"local build")
        self.assert_cold_copy(sdk)

    def test_missing_cargo_targets_rejected_before_copy(self):
        del self.files["examples/shared_dashboard.rs"]
        del self.files["tests/checkpoints.rs"]
        missing = r"Missing SDK files: examples/shared_dashboard\.rs, tests/checkpoints\.rs"
        for product in (self.archive(), self.directory()):
            with self.subTest(product=product.name):
                with self.assertRaisesRegex(ValueError, missing):
                    stage(product, self.destination)
                self.assertFalse(self.destination.exists())

    def test_previous_sdk_inventory_is_rejected_before_copy(self):
        for name in ("src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs"):
            del self.files[name]
        with self.assertRaises(ValueError) as error:
            stage(self.archive(), self.destination)
        self.assertEqual(str(error.exception),
                         "Missing SDK files: examples/shared_boards.rs, src/lifecycle.rs, src/transfer.rs")
        self.assertFalse(self.destination.exists())

    def test_required_sdk_additions(self):
        unix_check = runpy.run_path(str(SCRIPT.parents[1] / "package_macos.py"))["check_sdk_resources"]
        portable = runpy.run_path(str(SCRIPT.parents[1] / "portable.py"))["main"]
        sdk = self.directory()
        for name in ("src/lifecycle.rs", "src/transfer.rs", "examples/shared_boards.rs"):
            with self.subTest(missing=name):
                data = self.files.pop(name)
                (sdk / name).unlink()
                for product in (self.archive(), sdk):
                    with self.assertRaises(ValueError) as error:
                        stage(product, self.destination)
                    self.assertEqual(str(error.exception), f"Missing SDK files: {name}")
                    self.assertFalse(self.destination.exists())
                with self.assertRaisesRegex(ValueError, "Missing, empty or linked SDK resource") as error:
                    unix_check(sdk.parent)
                self.assertIn(str(sdk / name), str(error.exception))
                sources = [(f"sdk/{leaf}", sdk / leaf) for leaf in self.files]
                with patch.dict(portable.__globals__, files=lambda: sources), patch("sys.argv", ["portable.py"]):
                    with self.assertRaisesRegex(ValueError, "Missing release resources") as error:
                        portable()
                    self.assertIn(f"'sdk/{name}'", str(error.exception))
                self.files[name] = data
                (sdk / name).write_bytes(data)

    def test_wrong_case_is_rejected_even_on_case_insensitive_filesystems(self):
        self.files["src/Shared.rs"] = self.files.pop("src/shared.rs")
        for product in (self.archive(), self.directory()):
            with self.subTest(product=product.name):
                with self.assertRaisesRegex(ValueError, r"Unexpected SDK .*src/Shared\.rs"):
                    stage(product, self.destination)

    def test_unlisted_sdk_file_is_rejected(self):
        self.files["build.rs"] = b"unlisted build script"
        for product in (self.archive(), self.directory()):
            with self.subTest(product=product.name):
                with self.assertRaisesRegex(ValueError, r"Unexpected SDK .*build\.rs"):
                    stage(product, self.destination)

    def test_duplicate_zip_entry_is_rejected(self):
        path = self.archive()
        with ZipFile(path, "a") as archive, self.assertWarnsRegex(UserWarning, "Duplicate name"):
            archive.writestr("product/sdk/Cargo.lock", b"replacement")
        with self.assertRaisesRegex(ValueError, "Duplicate SDK path"):
            stage(path, self.destination)

    def test_linked_zip_file_is_rejected(self):
        del self.files["Cargo.toml"]
        path = self.archive()
        link = ZipInfo("product/sdk/Cargo.toml")
        link.create_system = 3  # Unix symlink metadata, including on Windows hosts.
        link.external_attr = (stat.S_IFLNK | 0o777) << 16
        with ZipFile(path, "a") as archive:
            archive.writestr(link, b"beacon/Cargo.toml")
        with self.assertRaisesRegex(ValueError, "Linked or special package entry"):
            stage(path, self.destination)

    def test_linked_directory_file_is_rejected(self):
        del self.files["Cargo.toml"]
        sdk = self.directory()
        link = sdk / "Cargo.toml"
        try:
            link.symlink_to("beacon/Cargo.toml")
        except OSError as error:
            if getattr(error, "winerror", None) != 1314:
                raise
            # Without Windows symlink privileges, simulate only this file's metadata.
            link.write_bytes(b"placeholder")
            lstat = Path.lstat

            def with_reparse_point(path):
                if path == link:
                    return SimpleNamespace(st_mode=stat.S_IFREG,
                                           st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT)
                return lstat(path)

            self.enterContext(patch.object(Path, "lstat", with_reparse_point))
        with self.assertRaisesRegex(ValueError, "Linked path in SDK input"):
            stage(sdk, self.destination)


if __name__ == "__main__":
    unittest.main()
