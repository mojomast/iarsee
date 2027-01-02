"""Synthetic macOS bundles; no Apple tools, build, signing or app launch required."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import os
from pathlib import Path
import plistlib
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).resolve().with_name("check_macos_bundle.py")
ROOT = SCRIPT.parents[1]
checker = runpy.run_path(str(SCRIPT))
sdk_files = runpy.run_path(str(SCRIPT.with_name("check_packaged_sdk.py")))["FILES"]


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def lipo_result(output="x86_64 arm64\n", status=0, error=""):
    return subprocess.CompletedProcess(["lipo"], status, output, error)


class ImageCreationTests(unittest.TestCase):
    def test_only_busy_creation_retries_and_persistent_failures_propagate(self):
        command = ["hdiutil", "create"]
        busy = subprocess.CompletedProcess(command, 1, stderr="hdiutil: create failed - Resource busy\n")
        success = subprocess.CompletedProcess(command, 0, stderr="")
        failure = subprocess.CompletedProcess(command, 1, stderr="Permission denied\n")
        build = checker["package"]["build_image"]
        for results in ([busy, success], [busy] * 3, [failure]):
            with self.subTest(results=results), patch("time.sleep") as wait, \
                    patch("subprocess.run", side_effect=results) as run, redirect_stderr(StringIO()):
                if results[-1] is success:
                    build(command)
                else:
                    with self.assertRaises(subprocess.CalledProcessError):
                        build(command)
                self.assertEqual(run.call_count, len(results))
                self.assertEqual(wait.call_count, len(results) - 1)


class MacBundleTests(unittest.TestCase):
    def setUp(self):
        self.lipo = self.enterContext(patch("subprocess.run", return_value=lipo_result()))
        self.enterContext(patch("sys.platform", "darwin"))
        root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=ROOT)))
        self.bundle = root / "Test Stage" / "iarsee.app"
        contents = self.bundle / "Contents"
        self.resources = contents / "Resources"
        self.plist = contents / "Info.plist"
        self.icon = self.resources / "iarsee.icns"
        self.binaries = [contents / "MacOS" / "iarsee"]
        write(self.icon, b"icns\x00\x00\x00\x14ic09\x00\x00\x00\x0cdata")
        checker["package"]["write_info_plist"](self.plist)
        self.info = plistlib.loads(self.plist.read_bytes())
        self.notices("universal")
        for name in checker["RESOURCES"]:
            self.assertTrue((ROOT / name).is_file(), name)
            write(self.resources / name, b"resource")
        for name in sdk_files:
            write(self.resources / "sdk" / name, b"sdk")
        for name in checker["desktop"]["THEMES"]:
            write(self.resources / "themes" / f"{name}.json", b"{}")
        for name in ("plugin.toml", "maple.wat", "package.toml"):
            relative = Path("catalog/maple") / name
            write(self.resources / relative, (ROOT / relative).read_bytes())
        for name in ("message-counter", "pulse", "tally", "quiz", "traffic", "studio", "faq"):
            self.manifest(name, f"{name}.wat")
            write(self.resources / "plugins" / name / f"{name}.wat", b"(module)")
        for name, sdk in (("poll", "poll.toml"), ("spark", "spark.toml"), ("beacon", "beacon/plugin.toml")):
            write(self.resources / "sdk" / sdk, self.manifest(name, name))
            self.binaries.append(self.resources / "plugins" / name / name)
        for path in self.binaries:
            write(path, bytes.fromhex("cafebabe") + b"fixture")
            path.chmod(0o755)

    def notices(self, arch):
        release = self.info["CFBundleGetInfoString"]
        write(self.resources / "NOTICES.txt", f"{release} for macOS ({arch}) — Notices\n".encode())

    def manifest(self, name, component):
        data = f'id = "{name}"\nversion = 1\ncomponent = "{component}"\n'.encode()
        write(self.resources / "plugins" / name / "plugin.toml", data)
        return data

    def invoke(self, *args, status=1):
        with redirect_stderr(StringIO()) as err, redirect_stdout(StringIO()) as out:
            result = checker["main"]([str(self.bundle), *args])
        self.assertEqual(result, status, err.getvalue() or out.getvalue())
        self.assertFalse(out.getvalue() if status else err.getvalue())
        return err.getvalue() if status else out.getvalue()

    def test_universal_checks_exactly_four_binaries_without_launching_them(self):
        self.assertIn("universal", self.invoke(status=0))
        self.assertEqual([call.args[0] for call in self.lipo.call_args_list],
                         [["lipo", "-archs", str(path)] for path in self.binaries])
        for call in self.lipo.call_args_list:
            self.assertFalse(call.kwargs.get("shell"))

    def test_thin_builds_and_binary_plist(self):
        self.plist.write_bytes(plistlib.dumps(self.info, fmt=plistlib.FMT_BINARY))
        for arch in ("arm64", "x86_64"):
            with self.subTest(arch=arch):
                self.notices(arch)
                self.lipo.return_value = lipo_result(arch)
                self.assertIn(arch, self.invoke("--arch", arch, status=0))
                self.lipo.return_value = lipo_result()
                self.assertIn(f"expected {arch}, got", self.invoke("--arch", arch))

    def test_mismatched_or_missing_slice_names_binary(self):
        for index, output in enumerate(("arm64", "x86_64", "arm64 arm64", "arm64 x86_64 i386")):
            with self.subTest(binary=self.binaries[index]):
                self.lipo.side_effect = [lipo_result()] * index + [lipo_result(output)]
                error = self.invoke()
                self.assertIn(str(self.binaries[index]), error)
                self.assertIn("expected arm64 x86_64", error)
                self.assertIn("--arch universal", error)

    def test_lipo_failure_is_not_a_pass_even_with_correct_stdout(self):
        self.lipo.return_value = lipo_result(status=1, error="invalid Mach-O")
        self.assertIn("lipo -archs exited 1: invalid Mach-O", self.invoke())
        for failure in (FileNotFoundError("missing"), subprocess.TimeoutExpired("lipo", 30)):
            self.lipo.side_effect = failure
            self.assertIn("Xcode command line tools", self.invoke())

    def test_non_macos_cannot_silently_skip_lipo(self):
        with patch("sys.platform", "linux"):
            self.assertIn("Run on macOS", self.invoke())
        self.lipo.assert_not_called()

    def test_plist_fields_match_release_and_bundle_layout(self):
        for key in ("CFBundleName", "CFBundleDisplayName", "CFBundleIdentifier", "CFBundlePackageType",
                    "CFBundleShortVersionString", "CFBundleVersion", "CFBundleGetInfoString",
                    "CFBundleExecutable", "CFBundleIconFile", "LSMinimumSystemVersion"):
            with self.subTest(key=key):
                self.plist.write_bytes(plistlib.dumps({**self.info, key: "../other"}))
                self.assertIn(key, self.invoke())
        self.lipo.assert_not_called()

    def test_renaissance_release_and_theme_inventory(self):
        version = "0.2.1-alpha.1"
        info = dict(self.info, CFBundleShortVersionString="0.2.1", CFBundleVersion="0.2.1",
                    CFBundleGetInfoString="iarsee 0.2.1-alpha.1 (Renaissance)")
        check = checker["desktop"]["check"]
        self.plist.write_bytes(plistlib.dumps(info))
        self.assertEqual(check(self.bundle, "macos", version), [])
        with patch.dict(checker["package"], CODENAME="Renaissance"):
            checker["check_plist"](self.plist, version)
        for key, wrong in (("CFBundleVersion", version), ("CFBundleShortVersionString", version),
                           ("CFBundleGetInfoString", "iarsee 0.2.1 (Renaissance)")):
            with self.subTest(key=key):
                self.plist.write_bytes(plistlib.dumps({**info, key: wrong}))
                self.assertIn(key, "\n".join(check(self.bundle, "macos", version)))
        self.plist.write_bytes(plistlib.dumps(info))
        themes = list((self.resources / "themes").glob("*.json"))
        self.assertEqual(len(themes), 17)
        for path in themes:
            path.unlink()
        errors = check(self.bundle, "macos", version)
        self.assertEqual(len(errors), 17)
        for path in themes:
            self.assertIn(str(path), "\n".join(errors))

    def test_legacy_theme_sets(self):
        for path in (self.resources / "themes").glob("*.json"):
            if path.stem not in ("aurora", "ember", "graphite", "orbit", "paper", "vermont"):
                path.unlink()
        for version in ("0.1.3", "0.2.0"):
            info = dict(self.info, CFBundleShortVersionString=version, CFBundleVersion=version)
            self.plist.write_bytes(plistlib.dumps(info))
            errors = checker["desktop"]["check"](self.bundle, "macos", version)
            if version == "0.1.3":
                self.assertEqual(errors, [])
            else:
                self.assertEqual(len(errors), 1)
                self.assertIn("ritz.json", errors[0])

    def test_invalid_plist_reports_path(self):
        for data in (b"not a plist", b'<?xml version="1.0"?><plist><dict>', plistlib.dumps([])):
            self.plist.write_bytes(data)
            self.assertIn(str(self.plist), self.invoke())
        self.lipo.assert_not_called()

    def test_missing_empty_truncated_and_imageless_icon(self):
        self.icon.unlink()
        self.assertIn(str(self.icon), self.invoke())
        for data in (b"", b"icns\x00\x00\x00\x08", b"icns\x00\x00\x00\x10ic09\x00\x00\x00\x20",
                     b"icns\x00\x00\x00\x11ic09\x00\x00\x00\x0cX"):
            self.icon.write_bytes(data)
            self.assertIn("ICNS", self.invoke())
        self.lipo.assert_not_called()

    def test_wrong_format_and_missing_executable(self):
        self.binaries[0].write_bytes(b"not Mach-O")
        self.binaries[-1].unlink()
        error = self.invoke()
        self.assertIn("wrong executable format", error)
        self.assertIn(str(self.binaries[-1]), error)
        self.lipo.assert_not_called()

    @unittest.skipIf(os.name == "nt", "Windows cannot represent Unix execute bits")
    def test_missing_execute_permission(self):
        self.binaries[1].chmod(0o644)
        self.assertIn("no executable permission bits", self.invoke())
        self.lipo.assert_not_called()

    def test_resource_integrity_before_lipo(self):
        for name in ("MACOS.md", "demos/ready-board/pixel.json", "assets/OFL.txt", "sdk/src/lib.rs",
                     "sdk/spark.toml", "themes/ritz.json", "plugins/faq/faq.wat",
                     "catalog/maple/maple.wat", "NOTICES.txt"):
            with self.subTest(resource=name):
                path = self.resources / name
                original = path.read_bytes()
                path.write_bytes(b"")
                self.assertIn(str(path), self.invoke())
                path.write_bytes(original)
        self.notices("arm64")
        self.assertIn("macOS (universal)", self.invoke())
        self.lipo.assert_not_called()

    def test_windows_component_rejected(self):
        self.manifest("poll", "poll.exe")
        self.assertIn("native component must select poll", self.invoke())
        self.lipo.assert_not_called()


if __name__ == "__main__":
    unittest.main()
