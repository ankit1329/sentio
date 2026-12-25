# Contributing

Bug reports and ideas are the most useful thing you can give: [open an issue](https://github.com/ankit1329/sentio/issues/new/choose).

For code, please open an issue first, so that nobody works on something that will not be merged.
Sentio is not open source: read the [licence](LICENSE.md), above all its part on contributions,
before you send a pull request.

```powershell
cargo build --release
cargo test
cargo clippy --all-targets
```

Two rules shape most decisions:

1. **A monitor must not be the load.** Say what a change costs in CPU and memory while idle.
2. **Every number must match Windows.** Compare new stats with Task Manager or the performance counters.

[How it works](docs/how-it-works.md) is the place to start reading.
