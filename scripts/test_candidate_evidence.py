"""Synthetic portable candidates; no build outputs, network or package execution."""
from hashlib import sha256
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
import warnings
import zipfile

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
import check_candidate_evidence as candidate


class CandidateTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=SCRIPTS.parent)
        self.addCleanup(temp.cleanup)
        self.archive = Path(temp.name) / "iarsee-windows-dev.zip"
        self.sidecar = self.archive.with_suffix(".zip.sha256")
        self.files = dict.fromkeys(sorted(candidate.REQUIRED), b"fixture")
        self.files["iarsee.exe"] = b"MZ synthetic desktop"

    def bind(self):
        reviewed = sha256(self.archive.read_bytes()).hexdigest()
        self.sidecar.write_bytes(f"{reviewed}  {self.archive.name}\r\n".encode())
        return reviewed

    def build(self, *extra, compression=zipfile.ZIP_DEFLATED):
        with zipfile.ZipFile(self.archive, "w", compression=compression) as package:
            for name, data in self.files.items():
                package.writestr(f"{self.archive.stem}/{name}", data)
            for entry in extra:
                if isinstance(entry, str):
                    entry = f"{self.archive.stem}/{entry}"
                package.writestr(entry, b"extra")
        return self.bind()

    def cli(self, reviewed, expected, *options):
        result = subprocess.run(
            [sys.executable, "-I", "-S", "-B", candidate.__file__, self.archive,
             "--reviewed-sha256", reviewed, *options],
            cwd=self.archive.parent, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, expected, result.stderr or result.stdout)
        report = json.loads(result.stdout)
        self.assertEqual(report["ok"], expected == 0)
        return report

    def test_report_without_extraction(self):
        reviewed = self.build()
        report = self.cli(reviewed.upper(), 0)
        self.assertEqual(report["archive_sha256"], reviewed)
        self.assertEqual(report["archive_bytes"], self.archive.stat().st_size)
        self.assertEqual(report["file_count"], len(self.files))
        self.assertEqual(report["sdk_file_count"], sum(n.startswith("sdk/") for n in self.files))
        self.assertEqual(report["uncompressed_bytes"], sum(map(len, self.files.values())))
        self.assertEqual(report["executable_count"], 4)
        exe = self.files["iarsee.exe"]
        self.assertEqual(report["executable_bytes"], len(exe))
        self.assertEqual(report["executable_sha256"], sha256(exe).hexdigest())
        self.assertEqual(set(self.archive.parent.iterdir()), {self.archive, self.sidecar})

    def test_rebuilt_archive_and_sidecar_cannot_replace_review(self):
        reviewed = self.build()
        original = self.sidecar.read_bytes()
        self.files["iarsee.exe"] += b"changed"
        self.build()
        self.assertIn("Sidecar", self.cli(reviewed, 1)["error"])
        self.sidecar.write_bytes(original)
        self.assertIn("ZIP differs", self.cli(reviewed, 1)["error"])

    def test_sidecar_binding(self):
        reviewed = self.build()
        alternate = self.sidecar.rename(self.sidecar.with_suffix(".txt"))
        self.cli(reviewed, 0, "--sidecar", alternate)
        self.cli(reviewed, 1)
        for text in (reviewed, reviewed + "  other.zip", alternate.read_text() * 2):
            self.sidecar.write_text(text, encoding="ascii")
            with self.assertRaisesRegex(ValueError, "Sidecar"):
                candidate.check(self.archive, reviewed)
        with self.assertRaisesRegex(ValueError, "64-digit"):
            candidate.check(self.archive, "x" * 64)

    def test_required_entries(self):
        for name in ("iarsee.exe", "sdk/Cargo.lock", "plugins/quiz/quiz.wat",
                     "themes/ritz.json", "catalog/maple/package.toml", "NOTICES.txt"):
            with self.subTest(name=name):
                data = self.files.pop(name)
                reviewed = self.build()
                with self.assertRaisesRegex(ValueError, "Missing package"):
                    candidate.check(self.archive, reviewed)
                self.files[name] = data

    def test_crc_even_for_optional_entry_with_matching_digest(self):
        self.files["optional.md"] = b"unique payload"
        self.build(compression=zipfile.ZIP_STORED)
        self.archive.write_bytes(self.archive.read_bytes().replace(b"unique payload", b"edited payload"))
        self.assertIn("CRC", self.cli(self.bind(), 1)["error"])

    def test_windows_collisions(self):
        with warnings.catch_warnings():
            warnings.filterwarnings("ignore", "Duplicate name:", UserWarning)
            for path in ("iarsee.exe", "IARSEE.EXE", "themes", "Themes/new", "README.md/x"):
                with self.subTest(path=path):
                    reviewed = self.build(path)
                    with self.assertRaisesRegex(ValueError, "collision"):
                        candidate.check(self.archive, reviewed)

    def test_bad_paths_and_special_entries(self):
        link = zipfile.ZipInfo(f"{self.archive.stem}/link")
        link.external_attr = stat.S_IFLNK << 16
        for path in (link, zipfile.ZipInfo("other/file"), "../x", "con.txt",
                     "dir./x", "file:stream", "sdk/extra", "sub/iarsee.exe", "plugins/maple/x"):
            with self.subTest(path=path):
                reviewed = self.build(path)
                with self.assertRaises(ValueError):
                    candidate.check(self.archive, reviewed)

    def test_raw_names_before_zipfile_normalization(self):
        # Windows normalizes backslashes on write, so patch both headers.
        self.build("dir/file")
        original = self.archive.read_bytes()
        for name in (b"dir\\file", b"dir\x00file"):
            self.archive.write_bytes(original.replace(b"dir/file", name))
            with self.assertRaisesRegex(ValueError, "Invalid Windows path"):
                candidate.check(self.archive, self.bind())

    def test_empty_and_malformed(self):
        self.files["iarsee.exe"] = b""
        self.assertIn("Empty", self.cli(self.build(), 1)["error"])
        self.archive.write_bytes(b"broken")
        self.assertIn("zip", self.cli(self.bind(), 1)["error"].lower())


if __name__ == "__main__":
    unittest.main()
