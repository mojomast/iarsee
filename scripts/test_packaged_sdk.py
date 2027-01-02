"""Exercise SDK staging with synthetic products only, without invoking Cargo."""

from pathlib import Path
import runpy
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZipInfo


SCRIPT = Path(__file__).resolve().with_name("check_packaged_sdk.py")
stage = runpy.run_path(str(SCRIPT))["stage"]

# Independent of the checker's allowlist so dropping a shipped file fails the test.
INVENTORY = {
    "Cargo.toml", "Cargo.lock", "README.md", "poll.toml", "spark.toml",
    "src/lib.rs", "src/shared.rs", "src/shared/checklist.rs", "src/shared/pixel_board.rs",
    "src/shared/poll.rs", "src/shared/sequencer.rs",
    "examples/poll.rs", "examples/spark.rs", "examples/shared_poll.rs",
    "examples/shared_sequencer.rs", "tests/shared.rs", "tests/checkpoints.rs",
    "spark/LICENSE.md", "spark/README.md",
    "beacon/Cargo.toml", "beacon/Cargo.lock", "beacon/README.md", "beacon/LICENSE",
    "beacon/THIRD_PARTY_NOTICES.md", "beacon/DEPENDENCY_LICENSES.txt",
    "beacon/plugin.toml", "beacon/src/main.rs", "beacon/src/relay.rs", "beacon/src/wire.rs",
}


class PackagedSdkTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch("subprocess.run", side_effect=AssertionError("unexpected subprocess")))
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

    def test_directory_excludes_local_cargo_outputs(self):
        sdk = self.directory()
        for target in (sdk / "target", sdk / "beacon" / "target"):
            target.mkdir()
            (target / "stale").write_bytes(b"local build")
        self.assert_cold_copy(sdk)

    def test_missing_integration_test_rejected_before_copy(self):
        del self.files["tests/checkpoints.rs"]
        for product in (self.archive(), self.directory()):
            with self.subTest(product=product.name):
                with self.assertRaisesRegex(ValueError, r"Missing SDK files: tests/checkpoints\.rs"):
                    stage(product, self.destination)
                self.assertFalse(self.destination.exists())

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
