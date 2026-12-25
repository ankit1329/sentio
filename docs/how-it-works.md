# How it works

One Rust program, `sentio-cli.exe`, is the service, the tray, the popup, the widget and the command
line. `Sentio.exe` is a small launcher without a console window.

```mermaid
flowchart LR
  W[Windows] --> C[collector] --> E[engine]
  E --> P[popup] & T[tray] & G[widget]
  E --> S[local server] --> D[dashboard, settings, CLI]
  E -. only if turned on .-> A[AI]
```

| File in `src/` | Does |
|---|---|
| `collector.rs`, `win.rs` | Read Windows |
| `classify.rs` | Name apps, tools and projects |
| `analysis.rs` | Group, rank, and find problems |
| `engine.rs` | The sampling loop and what everyone reads from |
| `popup.rs`, `widget.rs`, `widget/look.rs`, `paint.rs` | Draw the native windows with GDI+ |
| `server.rs`, `ui/` | The dashboard and Settings, on 127.0.0.1 |
| `stats.rs` | The list of stats, one line each |
| `ai.rs`, `provider/` | Insights and digests; one file per provider |

## Staying light

* One system call per reading lists every process with its counters. Memory, paging, disks and
  network adapters are asked directly. Performance counters are used only for CPU use, the GPU and
  the temperature.
* Listing processes is most of the cost, so it happens at most every second for the dashboard, every
  2 s for the popup and every 10 s while only the widget or the tray shows.
* The widget reads only what it shows and redraws only what changed. The tray sleeps in between.
* Command lines and working directories are read once per development tool, then now and then.
* When nobody is looking, Sentio runs in Windows' efficiency mode.

## Alerts

Commit near its limit, low RAM, paging, an oversubscribed or throttled CPU, slow or full disks,
TIME_WAIT pressure, handle and memory leaks, Defender scanning builds, WSL holding memory, process
swarms and dev servers left idle on a port. Each must last a while before it shows.

## Adding things

* **A theme** is one block in `src/ui/themes.css`.
* **A stat** is one line in `src/stats.rs` and where its value comes from.
* **An AI provider** is one file in `src/provider/`, listed in `src/provider.rs`.
