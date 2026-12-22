# Sentio

A featherweight resource monitor for a Windows developer machine that runs many
parallel jobs (AI coding sessions, builds, dev servers, browsers, WSL/Docker).
It tells you **what is using what**, grouped the way you think about it, and
lets Claude explain it in a sentence instead of a wall of charts.

**Desktop:** a tray icon whose core shows the machine's state (mint calm, amber busy,
tangerine strained, rose critical; flashes briefly when something turns critical) and a
liquid-glass popup: real Windows acrylic behind a transparent WebView2 page, opened from the
icon, the Start Menu, `sentio popup` or **Ctrl+Alt+S**. Click a CPU, Memory, Disk or GPU tile to list
what is using it; rest the pointer on a tile to get Claude's explanation. Seven themes (Sentio Night/Day, Tokyo Night, Catppuccin
Mocha, Dracula, Nord, GitHub Dark) apply to the popup, dashboard and settings alike.

The popup runs as its own process (`sentio ui`) and exits a minute after it is closed, so the
always-on service never loads WebView2: it idles at ~0.1% CPU and ~12 MB private memory.
While open, the popup costs ~250–300 MB (WebView2) and about 2% of a 14-thread CPU
(more with Motion set to Full), all returned when it exits.

## Use

Two files, like python.exe / pythonw.exe: **Sentio.exe** is the app you double-click (no console window); **sentio-cli.exe** is the service and the terminal commands. Keep them in the same folder; the `dist` folder is a portable copy.


```powershell
cargo build --release
.\target\release\Sentio.exe            # double-click app: starts Sentio and opens the popup
.\target\release\sentio-cli.exe top    # the command line (all commands below)
```

| Command | What it does |
|---|---|
| `sentio` / `sentio popup` | Start the service if needed and open the popup |
| `sentio dashboard` | The full dashboard in the browser |
| `sentio ai-check [--yes] [--apply]` | Find the cheapest model and effort that still writes good insights |
| `sentio top [--mode app\|project\|process] [--top N] [--json]` | What is using the machine now (works without the service too) |
| `sentio insight [overall\|cpu\|memory\|io\|gpu\|faults\|handles\|net] [--fresh]` | Claude's take on what matters right now |
| `sentio digest [day\|hour] [--date YYYY-MM-DD] [--generate]` | Aggregated usage for the period; `--generate` adds Claude's narrative |
| `sentio status` / `start` / `stop` / `restart` / `serve` | Service control; `status` shows its own overhead and AI spend |
| `sentio install [--no-autostart]` / `uninstall [--purge]` | Per-user install, no admin; adds the `sentio` command to PATH |

## What it watches

* **CPU**: utility, clock vs base (throttling), run queue, busiest core
* **Memory**: commit vs commit limit (what really fails allocations), available RAM, hard-fault paging
* **Disk**: busy %, latency, queue, read/write per physical disk; free space per volume
* **GPU**: busiest engine, per process; dedicated/shared memory
* **Network**: throughput, established, TIME_WAIT (port exhaustion), listening ports per process
* **Per process**: CPU, private commit, I/O, hard faults, GPU, handles, threads, TCP, ports, idle time

The top consumers for each resource can be grouped by **app** (Chrome ×38, WSL / VM, Rust toolchain),
**project** (git repo or worktree from the process's working directory, inherited by its children,
e.g. `storefront ▸ feat-x`) or **process** (`node · vite`, `python · pytest`, MCP servers by name).

Findings are debounced rules: commit near limit, low RAM, paging, CPU oversubscribed or
throttled, slow or busy disk, low free space, TIME_WAIT pressure, handle and memory leaks,
Defender scanning builds, WSL holding memory, process swarms, dev servers idle for 2h+ on a port.

## Claude

Insights and digests use the Claude API (official Rust SDK) on a worker thread that only exists
while a call is in flight. Every call is checked against a monthly budget first.

Credentials: paste an API key in Settings (applies at once), or `ant auth login` (or set `ANTHROPIC_API_KEY`) and restart the service.

Settings live at http://127.0.0.1:7878/settings (tray menu › Settings) and apply instantly (the port and the tray switch after a restart, offered on the page); they are stored in `%USERPROFILE%\.sentio\config.json`. AI settings: model, effort, monthly budget, hover insights and delay, answer reuse, automatic insight on critical, daily/hourly digests.

**Default model:** Claude Haiku 5.5 at low effort, provisional until the model check measures it. The check runs once by itself as soon as Claude credentials exist (about $0.30): six questions on this machine's data (two with a known right answer) through Haiku 5.5 low/medium, Sonnet 5.5 low and Opus 5.5 low, scored on grounding, naming the real culprit, severity and format; the cheapest candidate within 0.05 of the best score that answers in under 6 s becomes the default.

Example of the file:

```json
{
  "port": 7878, "top_n": 5, "sample_ms_active": 1000, "sample_ms_idle": 3000,
  "ai": { "enabled": true, "model": "claude-haiku-5-5", "effort": "low",
          "monthly_budget_usd": 5.0, "auto_anomaly": true,
          "digest_hourly": false, "digest_daily_at": "18:00" }
}
```

## Footprint

One `NtQuerySystemInformation` call per tick for every process, a handful of PDH counters, and the
TCP table. Command lines and working directories are read once per dev-tool process and refreshed
every 30 s. Sampling slows to every 3 s when nobody is looking. The service is localhost-only,
rejects foreign Host headers, and POSTs need an `X-Sentio` header.

## Data

`%USERPROFILE%\.sentio\`: `history\YYYY-MM-DD.jsonl` (one line per minute, kept 14 days),
`events.jsonl` (findings starting and ending), `digests\`, `usage.json` (AI spend), `sentio.log`,
and `webview\` (the popup's browser cache). Nothing needs cleaning by hand: history and digests
older than **Keep history (days)** are deleted at start and once a day, and the event log is halved
when it passes 2 MB.
