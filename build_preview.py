"""Build portable binaries without embedding the developer's home directory."""
import os
from pathlib import Path
import subprocess


def build(manifest, output, *options):
    env = os.environ.copy()
    env["CARGO_ENCODED_RUSTFLAGS"] = f"--remap-path-prefix={Path.home()}=/build"
    if manifest in ("Cargo.toml", "sdk/beacon/Cargo.toml"):
        # AWS-LC also embeds C diagnostic paths via __FILE__.
        env["CC_x86_64_pc_windows_msvc"] = (
            "clang --no-default-config --driver-mode=cl --target=x86_64-pc-windows-msvc"
        )
        env["CFLAGS_x86_64_pc_windows_msvc"] = f"/clang:-ffile-prefix-map={Path.home()}=/build"
    subprocess.run([
        "cargo", "build", "--locked", "--release", "--quiet", "--manifest-path",
        manifest, "--target-dir", output, *options,
    ], check=True, env=env)


if __name__ == "__main__":
    build("Cargo.toml", "target")
    build("sdk/Cargo.toml", "target/sdk", "--examples")
    build("sdk/beacon/Cargo.toml", "target/beacon")
