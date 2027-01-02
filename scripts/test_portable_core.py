"""Exercise the portable checker, including an offline path-only Cargo fixture."""

from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from importlib.util import module_from_spec, spec_from_file_location
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = spec_from_file_location("check_portable_core", Path(__file__).with_name("check_portable_core.py"))
checker = module_from_spec(spec)
spec.loader.exec_module(checker)


LINUX = "x86_64-unknown-linux-gnu"
PACKAGES = {
    "crates/room-core": "iarsee-room-core",
    "crates/room-apps": "iarsee-room-apps",
    "sdk": "iarsee-sdk",
}


class PortableCoreTests(unittest.TestCase):
    def setUp(self):
        self.errors = self.enterContext(redirect_stderr(StringIO()))
        self.enterContext(redirect_stdout(StringIO()))

    def test_rejects_missing_unsupported_and_injected_targets_before_cargo(self):
        with patch("subprocess.run") as run:
            for args in ([], ["--target", "all"], ["--target", "x86_64-pc-windows-msvc"],
                         ["--target", "custom.json"], ["--target", LINUX + "; echo unexpected"]):
                with self.subTest(args=args), self.assertRaises(SystemExit) as exc:
                    checker.main(args)
                self.assertEqual(exc.exception.code, 2)
            run.assert_not_called()

    def test_requires_manifest_and_lockfile_before_cargo(self):
        with patch("subprocess.run") as run:
            for missing in ("Cargo.toml", "Cargo.lock"):
                with self.subTest(missing=missing), patch.object(Path, "is_file", lambda p: p.name != missing):
                    self.assertEqual(checker.main(["--target", LINUX]), 1)
                    self.assertIn(missing, self.errors.getvalue())
            run.assert_not_called()

    def test_serial_locked_checks_use_private_build_and_temp_directories(self):
        original = os.environ.copy()
        for guest in (LINUX, "aarch64-apple-darwin", "aarch64-linux-android", "aarch64-apple-ios"):
            calls = []
            builds = set()

            def fake_cargo(cmd, *, cwd, env, check, **kwargs):
                self.assertIsInstance(cmd, list)
                self.assertEqual(cmd[0], "cargo")
                self.assertFalse(kwargs.get("shell"))
                self.assertTrue(check)
                self.assertEqual(cwd, checker.ROOT)
                self.assertIn("--locked", cmd)
                self.assertIn("--offline", cmd)
                for key, expected in {"CARGO_NET_OFFLINE": "true", "RUSTUP_AUTO_INSTALL": "0",
                                      "CARGO_BUILD_JOBS": "1", "CARGO_PROFILE_DEV_DEBUG": "0",
                                      "CARGO_PROFILE_TEST_DEBUG": "0"}.items():
                    self.assertEqual(env[key], expected)
                tmp = Path(env["TMP"])
                self.assertEqual(tmp.parent, cwd / "target")
                self.assertTrue(tmp.is_dir())
                self.assertEqual(env["TEMP"], env["TMPDIR"])
                self.assertEqual(env["TEMP"], str(tmp))
                self.assertEqual(env["CARGO_BUILD_BUILD_DIR"], env["CARGO_TARGET_DIR"])
                self.assertEqual(Path(env["CARGO_TARGET_DIR"]).parent, tmp)
                builds.add(tmp)
                manifest = Path(cmd[cmd.index("--manifest-path") + 1])
                self.assertEqual(manifest.name, "Cargo.toml")
                crate = manifest.parent.relative_to(cwd).as_posix()
                calls.append((cmd[1], crate))
                if cmd[1] == "tree":
                    self.assertEqual(cmd[cmd.index("--edges") + 1], "normal")
                    return subprocess.CompletedProcess(cmd, 0, f"{PACKAGES[crate]} v1.0.0\n")
                self.assertEqual(cmd[cmd.index("--target") + 1], guest)
                self.assertIn("--all-targets", cmd)
                self.assertIn("-j1", cmd)

            with self.subTest(guest=guest), patch("subprocess.run", side_effect=fake_cargo):
                self.assertEqual(checker.main(["--target", guest]), 0)
                self.assertEqual(calls, [(verb, crate) for verb in ("tree", "check") for crate in PACKAGES])
                self.assertEqual(len(builds), 1)
                self.assertFalse(builds.pop().exists())
                self.assertEqual(os.environ.copy(), original)

    def test_cargo_errors_stop_the_run_and_clean_up(self):
        trees = [subprocess.CompletedProcess([], 0, f"{name} v1.0.0\n") for name in PACKAGES.values()]
        failures = [
            [FileNotFoundError("cargo")],
            [subprocess.CalledProcessError(101, ["cargo", "tree"])],
            [*trees, subprocess.CalledProcessError(101, ["cargo", "check"])],
        ]
        for responses in failures:
            with self.subTest(error=responses[-1]), patch("subprocess.run", side_effect=responses) as run:
                self.assertEqual(checker.main(["--target", LINUX]), 1)
                self.assertEqual(run.call_count, len(responses))
                self.assertFalse(Path(run.call_args.kwargs["env"]["TMP"]).exists())

    def test_dependency_boundary(self):
        root = "iarsee-room-core"
        tree = f"{root} v0.2.0 (/path with spaces/gpui)\nserde v1.0.0\nserde_core v1.0.0 (*)\n"
        checker.check_tree(root, tree)
        for name in ("iarsee", "iarsee-native", "gpui", "gpui-kit", "iarsee-private-store",
                     "rusqlite", "secret-service", "iarsee-direct", "tokio", "reqwest",
                     "tailcat-rust", "openmls", "openmls_rust_crypto", "unknown-backend"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, name):
                checker.check_tree(root, tree + f"{name} v1.0.0 (*)\n")
        for invalid in ("", "iarsee-sdk v0.1.0\n"):
            with self.assertRaises(ValueError):
                checker.check_tree(root, invalid)

    def test_real_tree_finds_renamed_transitive_optional_windows_dependency(self):
        # A synthetic SDK reaches gpui-kit via serde only on Windows. OpenMLS
        # is present in the lockfile solely for tests and must stay out of the audit.
        root = Path(self.enterContext(tempfile.TemporaryDirectory(dir=checker.ROOT)))
        sdk = root / "sdk"
        manifests = {
            "iarsee-sdk": """[target.'cfg(windows)'.dependencies]
serde = { path = "serde", optional = true }
[dev-dependencies]
openmls = { path = "openmls" }
""",
            "serde": '[dependencies]\nbackend = { package = "gpui-kit", path = "../gpui-kit" }\n',
            "gpui-kit": "",
            "openmls": "",
        }
        lock = "version = 4\n"
        for name, dependencies in manifests.items():
            crate = sdk if name == "iarsee-sdk" else sdk / name
            (crate / "src").mkdir(parents=True)
            (crate / "src/lib.rs").touch()
            package = f'name = "{name}"\nversion = "1.0.0"\n'
            (crate / "Cargo.toml").write_text(f'[package]\n{package}edition = "2024"\n{dependencies}',
                                              encoding="utf-8")
            lock += f"\n[[package]]\n{package}"
            if name == "iarsee-sdk":
                lock += 'dependencies = ["openmls", "serde"]\n'
            elif name == "serde":
                lock += 'dependencies = ["gpui-kit"]\n'
        (sdk / "Cargo.lock").write_text(lock, encoding="utf-8")
        with patch.object(checker, "ROOT", root), patch.object(checker, "CRATES", {"sdk": "iarsee-sdk"}):
            self.assertEqual(checker.main(["--target", LINUX]), 1)
        self.assertIn("unapproved normal dependencies: gpui-kit", self.errors.getvalue())
        self.assertNotIn("openmls", self.errors.getvalue())


if __name__ == "__main__":
    unittest.main()
