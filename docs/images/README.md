# Pictures

All of them show a made-up PC (`src/showcase.rs`), drawn by the app itself. To take them again:

```powershell
$env:USERPROFILE = "$env:TEMP\sentio-showcase"   # keeps your own settings out of it
$env:ANTHROPIC_API_KEY = "sample"                # shows the AI parts; nothing is sent
$env:SHOWCASE_SECS = 900
cargo test showcase -- --ignored
```

and in a second window `node docs/images/source/shoot.mjs`, `dashboard` first.
