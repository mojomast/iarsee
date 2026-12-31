# Channel sparkline

This is a Rust port of the fixed-point sparkline algorithm from Zach Holman's
[spark](https://github.com/holman/spark/blob/5ef0299542776a180179fef32ccc175179f69709/spark),
pinned at commit `5ef0299542776a180179fef32ccc175179f69709`. It is MIT
licensed; the original notice is in [LICENSE.md](LICENSE.md). The expected
charts in the tests come from the
[upstream tests](https://github.com/holman/spark/blob/5ef0299542776a180179fef32ccc175179f69709/spark-test.sh).

The port uses true extrema for negative-only and very large data (upstream
initializes its extrema to zero and `0xffffffff`) and wider arithmetic to
avoid overflow. Commands accept signed 64-bit integers, truncating a decimal
suffix like upstream; invalid command input is rejected atomically. Chat
accepts exactly `sample` and one signed 64-bit integer.

Build from the project root:

```powershell
cargo test --manifest-path sdk/Cargo.toml --example spark --target-dir target/sdk
cargo build --release --manifest-path sdk/Cargo.toml --example spark --target-dir target/sdk
```

Copy `target/sdk/release/examples/spark.exe` and `sdk/spark.toml` into
`plugins/spark/`, naming the manifest `plugin.toml`. Launch iarsee with
`--native-app` and the executable's absolute path, select a channel and choose
**Trust & run** in `/demos spark`. See [the SDK](../README.md) for the
native plugin setup and security notes.

Open with `/app spark` or append values with `/app spark 1 2 3 4`. Channel
messages such as `sample 17` append one value. Only the latest 32 values are
kept in memory. Demo appends example data; Undo restores the state before the
last append or Clear (one level); Clear empties the chart and resets the gap
warning. Share previews a summary for optional insertion into the composer.
The warning indicates missed chat events, not necessarily missed samples.
