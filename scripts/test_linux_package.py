"""Exercise the Debian layout check with disposable files and no build or launch."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
import os
from pathlib import Path
import runpy
import stat
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch


ROOT = Path(__file__).resolve().parents[1]
main = runpy.run_path(str(ROOT / "scripts/check_linux_package.py"))["main"]
THEMES = ("aurora", "ember", "graphite", "orbit", "paper", "vermont", "ritz",
          "after-hours", "arcade", "candy", "electric-dreams", "green-machine",
          "mainframe", "millennium", "personal-space", "treehouse", "workbench")


class LinuxPackageTests(unittest.TestCase):
    def setUp(self):
        scratch = self.enterContext(tempfile.TemporaryDirectory(dir=ROOT))
        self.root = Path(scratch) / "extracted deb"
        self.modes = {}
        if os.name == "nt":
            # NTFS does not preserve Linux permissions. Use real chmod on CI.
            lstat = Path.lstat

            def fixture_stat(path):
                info = lstat(path)
                if path in self.modes and stat.S_ISREG(info.st_mode):
                    return SimpleNamespace(st_mode=stat.S_IFREG | self.modes[path], st_size=info.st_size)
                return info

            self.enterContext(patch.object(Path, "lstat", fixture_stat))

        self.launcher = self.binary("usr/bin/iarsee")
        source = ROOT / "packaging/linux"
        self.desktop = self.write("usr/share/applications/iarsee.desktop",
                                  (source / "iarsee.desktop").read_bytes())
        self.metadata = self.write("usr/share/metainfo/io.github.mojomast.iarsee.appdata.xml",
                                   (source / "iarsee.appdata.xml").read_bytes())
        icons = "usr/share/icons/hicolor"
        self.svg = self.write(f"{icons}/scalable/apps/iarsee.svg", (ROOT / "assets/mark.svg").read_bytes())
        self.icons = {}
        for size in (256, 128, 64, 48):
            self.icons[size] = self.write(f"{icons}/{size}x{size}/apps/iarsee.png",
                                          b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" + size.to_bytes(4, "big") * 2)

        resources = "usr/share/iarsee"
        for name in ("docs/NOTICES.txt", "assets/OFL.txt", "assets/iarsee.png",
                     "plugins/iarsee.wit", "plugins/app.wit", "plugins/command.wit",
                     "catalog/maple/package.toml", "catalog/maple/maple.wat", "catalog/maple/plugin.toml"):
            self.write(f"{resources}/{name}")
        for name in THEMES:
            self.write(f"{resources}/themes/{name}.json")
        for demo in ("ready", "switches", "gravity", "pixel"):
            self.write(f"{resources}/demos/ready-board/{demo}.json")
        for app in ("message-counter", "pulse", "tally", "traffic", "studio", "faq", "quiz"):
            for path in (ROOT / "plugins" / app).iterdir():
                if path.suffix in (".toml", ".wat"):
                    self.write(f"{resources}/plugins/{app}/{path.name}", path.read_bytes())
        for app in ("poll", "spark", "beacon"):
            source = ROOT / "sdk" / ("beacon/plugin.toml" if app == "beacon" else f"{app}.toml")
            folder = f"{resources}/plugins/{app}"
            self.write(f"{folder}/plugin.toml", source.read_bytes().replace(b'.exe"', b'"'))
            self.binary(f"{folder}/{app}")

    def write(self, name, content=b"fixture"):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
        return path

    def mode(self, path, mode):
        if os.name == "nt":
            self.modes[path] = mode
        else:
            path.chmod(mode)

    def binary(self, name):
        path = self.write(name, b"\x7fELF")
        self.mode(path, 0o755)
        return path

    def rejects(self, reason, root=None):
        with redirect_stderr(StringIO()) as errors:
            self.assertEqual(main([str(root or self.root)]), 1)
        self.assertIn(reason, errors.getvalue())

    def test_generated_layout_and_cli_root(self):
        with redirect_stdout(StringIO()):
            self.assertEqual(main([str(self.root)]), 0)
        self.rejects("usr/bin/iarsee", self.root / "usr")

    def test_desktop_requires_explicit_case_sensitive_settings(self):
        text = self.desktop.read_text(encoding="utf-8")
        for old, new, reason in (
            ("Exec=iarsee", "Exec=iarsee --flag", "Exec"),
            ("Exec=iarsee", "exec=iarsee", "Exec"),
            ("Icon=iarsee", "Icon=/tmp/iarsee.png", "Icon"),
            ("Terminal=false", "Terminal=true", "Terminal"),
            ("Type=Application", "Type=Link", "Type"),
            ("Exec=iarsee", "Exec=iarsee\nTryExec=other", "TryExec"),
            ("Exec=iarsee", "Exec=iarsee\nExec=other", "Exec"),
            ("Icon=iarsee", "[Desktop Action Other]\nIcon=iarsee", "Icon"),
        ):
            with self.subTest(new=new):
                self.desktop.write_text(text.replace(old, new), encoding="utf-8")
                self.rejects(reason)

    def test_appstream_desktop_id(self):
        self.metadata.write_bytes(self.metadata.read_bytes().replace(b"iarsee.desktop", b"other.desktop"))
        self.rejects("AppStream")

    def test_appstream_requires_current_alpha_first(self):
        data = self.metadata.read_bytes()
        for original, replacement in ((b"0.2.1-alpha.1", b"0.2.0"),
                                      (b"development", b"stable"),
                                      (b"<releases>", b'<releases><release version="0.2.0"/>')):
            with self.subTest(replacement=replacement):
                self.metadata.write_bytes(data.replace(original, replacement))
                self.rejects("AppStream development release")

    def test_icon_dimensions_format_and_presence(self):
        self.icons[48].write_bytes(self.icons[64].read_bytes())
        self.rejects("48x48")
        self.icons[48].unlink()
        self.rejects("48x48/apps/iarsee.png")
        self.svg.write_bytes(b"<html/>")
        self.rejects("SVG")

    def test_executable_modes_and_format(self):
        for path in (self.launcher, self.root / "usr/share/iarsee/plugins/spark/spark"):
            for mode in (0o644, 0o700, 0o777):
                with self.subTest(path=path, mode=mode):
                    self.mode(path, mode)
                    self.rejects("0755")
                    self.mode(path, 0o755)
        self.launcher.write_bytes(b"MZ")
        self.rejects("ELF")

    def test_missing_or_empty_resources(self):
        for name in ("assets/iarsee.png", *(f"themes/{theme}.json" for theme in THEMES),
                     "catalog/maple/maple.wat",
                     "plugins/message-counter/counter.wat", "plugins/poll/poll",
                     "plugins/app.wit", "docs/NOTICES.txt", "demos/ready-board/pixel.json"):
            with self.subTest(name=name):
                path = self.root / "usr/share/iarsee" / name
                original = path.read_bytes()
                path.write_bytes(b"")
                self.rejects(name)
                path.unlink()
                self.rejects(name)
                path.write_bytes(original)
                if name == "plugins/poll/poll":
                    self.mode(path, 0o755)

    def test_manifest_cannot_select_another_component(self):
        self.write("usr/share/iarsee/plugins/poll/plugin.toml", b'id="poll"\ncomponent="poll.exe"')
        self.rejects("expected poll to select poll")

    def test_rejects_links_before_reading_payload(self):
        outside = self.root.parent / "outside"
        outside.mkdir()
        link = self.root / "unused"
        try:
            link.symlink_to(outside, target_is_directory=True)
        except OSError as exc:
            if getattr(exc, "winerror", None) == 1314:
                self.skipTest("Windows symlink privilege unavailable")
            raise
        with patch.object(Path, "open", side_effect=AssertionError("read before link check")):
            self.rejects("Linked package path")
            self.rejects("Linked package path", link)
            self.rejects("Linked package path", link / "nested")
            link.unlink()
            self.desktop.rename(outside / "entry")
            self.desktop.symlink_to(outside / "entry")
            self.rejects("Linked package path")

    def test_link_and_reparse_modes_before_descent(self):
        lstat = Path.lstat

        def fixture_stat(path):
            if path == linked:
                return info
            return lstat(path)

        symlink = SimpleNamespace(st_mode=stat.S_IFLNK)
        junction = SimpleNamespace(st_mode=stat.S_IFDIR,
                                   st_file_attributes=stat.FILE_ATTRIBUTE_REPARSE_POINT)
        for linked, info in ((self.root, symlink), (self.root / "usr", junction),
                             (self.desktop, symlink)):
            with self.subTest(path=linked), patch.object(Path, "lstat", fixture_stat):
                self.rejects("Linked package path")


if __name__ == "__main__":
    unittest.main()
