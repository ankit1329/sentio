# Sentio

A featherweight resource monitor for a Windows developer machine that runs many
parallel jobs (AI coding sessions, builds, dev servers, browsers, WSL/Docker).
It tells you **what is using what**, grouped the way you think about it, and
lets AI explain it in a sentence instead of a wall of charts.

**Desktop:** a tray icon whose core shows the machine's state (mint calm, amber busy,
tangerine strained, rose critical; flashes briefly when something turns critical) and a
liquid-glass popup: a native window over real Windows acrylic, opened from the
icon, the Start Menu, `sentio popup` or **Ctrl+Alt+S**. Its tiles show the stats you pick in
Settings; click one to list what is using it, or rest the pointer on it to have AI explain it.

**Widget:** an optional small reading that floats anywhere, the taskbar included
([more below](#widget)).

**Themes:** fifteen, applied to the popup, widget, dashboard and settings alike. Seven are
palettes (Sentio Night/Day, Tokyo Night, Catppuccin Mocha, Dracula, Nord, GitHub Dark); eight
also change shape, type or outline (Terminal, High Contrast, Graphite, Ember, Abyss, Neon,
Paper, Sakura). A theme is one block in `src/ui/themes.css`.

Clicking an alert or a row opens the dashboard in the browser; **Clicks open the dashboard** in
Settings turns that off, and the popup then has nothing that leads there.

The popup is drawn by Sentio itself (no web view) and exists only while it is open. Measured
on a 14-thread laptop with about 480 processes:

| State | CPU (share of one core) | Private memory |
|---|---|---|
| Tray only | about 0.3% | 6–10 MB |
| Widget showing | about 0.6% for CPU and RAM; about 2% for six animated gauges with GPU (5% at 100 ms) | 4–11 MB |
| Popup open | about 3% | 14–19 MB |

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
| `sentio widget [on\|off\|reset]` | Show or hide the floating widget, or put it back in its corner |
| `sentio ai-check [--yes] [--apply]` | Find the cheapest model and effort that still writes good insights |
| `sentio top [--mode app\|project\|process] [--top N] [--json]` | What is using the machine now (works without the service too) |
| `sentio insight [overall\|cpu\|memory\|io\|gpu\|faults\|handles\|net] [--fresh]` | AI's take on what matters right now |
| `sentio digest [day\|hour] [--date YYYY-MM-DD] [--generate]` | Aggregated usage for the period; `--generate` adds an AI narrative |
| `sentio status` / `start` / `stop` / `restart` / `serve` | Service control; `status` shows its own overhead and AI spend |
| `sentio install [--no-autostart]` / `uninstall [--purge]` | Per-user install, no admin; adds the `sentio` command to PATH |

## What it watches

The popup's tiles and the widget can each show any of these 27 stats, in any order (Settings):

| Group | Stats |
|---|---|
| Processor | CPU use, temperature, clock speed, busiest core, work waiting for the CPU |
| Memory | RAM in use, committed memory, paging from disk |
| Graphics | GPU use, video memory |
| Disk | Read speed, write speed, activity, response time, free space, drive temperature |
| Network | Download, upload, open connections |
| Power | Battery, battery power, time left |
| System | Busiest app, processes, threads, handles, time since restart |

* **RAM or committed?** RAM is the physical memory in use, the figure Task Manager shows; the PC slows
  down when it is nearly full. Committed is all the memory Windows has promised to apps, backed by RAM
  plus the page file; at its limit apps fail or crash. Sentio shows RAM and warns about both.
* **Temperatures** come from Windows' own sensor and the drive itself. A PC that does not report
  one shows "–". Fan speed and per-core temperatures would need an administrator driver.
* **Video memory** is the card's own on a dedicated GPU. Integrated graphics borrow RAM, so the
  same memory is also part of the RAM figure.
* **Per process**: CPU, RAM (private working set), committed memory, I/O, hard faults, GPU, handles,
  threads, TCP, ports, idle time

The top consumers for each resource can be grouped by **app** (Chrome ×38, WSL / VM, Rust toolchain),
**project** (git repo or worktree from the process's working directory, inherited by its children,
e.g. `storefront ▸ feat-x`) or **process** (`node · vite`, `python · pytest`, MCP servers by name).

Findings are debounced rules: commit near limit, low RAM, paging, CPU oversubscribed or
throttled, slow or busy disk, low free space, TIME_WAIT pressure, handle and memory leaks,
Defender scanning builds, WSL holding memory, process swarms, dev servers idle for 2h+ on a port.

## Widget

Turn it on in Settings, from the tray menu or with `sentio widget on`.

| Design | Shows |
|---|---|
| Strip | State dot and the numbers in one line |
| Two rows | The same in two lines |
| Rings | A gauge around each icon |
| Trace | Recent history as small graphs |
| Bars | A small meter beside each number |
| Headline | What is going on, in words |
| Mark | Just the logo, its core coloured by state |
| Card | Everything, for the desktop (becomes a strip on the taskbar) |

All but Mark also come in a vertical version. Drag the widget to move it; pull an end to make it
longer, a side to make it bigger, or use Ctrl + wheel; right-click for its menu. Dropped on the
taskbar it shrinks to fit and stays above it, even while Start is open. Resting the pointer on it opens the popup, which
closes again when you move away unless you click. Lock, hover and click actions, where the
popup opens, background strength, opacity, font, text size, colours, its own theme, snapping, click-through and hiding in full screen are in
Settings.

Animations (hover, gliding gauges, a pulse when something turns critical) run only while
something is changing, and follow **Motion** in Settings and Windows' own animation switch.

Numbers can be named with icons, labels, both or nothing. When the chosen stats do not fit, the
widget uses more lines, then smaller text, and at last shows how many are left out ("+3").

It redraws only when a number it shows changes. **Data updates every** in Settings (100 ms to 5 s,
1 s by default) covers the widget, popup and dashboard alike; the list of processes is read once a
second at most for the dashboard, every 2 s for the popup, and every 10 s while only the widget
shows.

## AI

Insights and digests run on a worker thread that only exists while a call is in flight. The app
itself says only "AI"; everything about a provider (models, prices, credentials, the call) is
one file in `src/provider/`, listed in `src/provider.rs`. There is one today, Anthropic, through
its official Rust SDK. Every call is checked against a monthly budget first.

Credentials: paste an API key in Settings (applies at once), or `ant auth login` (or set `ANTHROPIC_API_KEY`) and restart the service.

Settings live at http://127.0.0.1:7878/settings (tray menu › Settings) and apply instantly (the port and the tray switch after a restart, offered on the page); they are stored in `%USERPROFILE%\.sentio\config.json`. AI settings: model, effort, monthly budget, hover insights and delay, answer reuse, automatic insight on critical, daily/hourly digests.

**Default model:** Claude Haiku 5.5 at low effort, provisional until the model check measures it. The check runs once by itself as soon as credentials exist (about $0.30): six questions on this machine's data (two with a known right answer) through Haiku 5.5 low/medium, Sonnet 5.5 low and Opus 5.5 low, scored on grounding, naming the real culprit, severity and format; the cheapest candidate within 0.05 of the best score that answers in under 6 s becomes the default.

Example of the file:

```json
{
  "port": 7878, "top_n": 5, "sample_ms_active": 1000, "sample_ms_idle": 5000,
  "ai": { "enabled": true, "model": "claude-haiku-5-5", "effort": "low",
          "monthly_budget_usd": 5.0, "auto_anomaly": true,
          "digest_hourly": false, "digest_daily_at": "18:00" }
}
```

## Footprint

One `NtQuerySystemInformation` call per tick for every process (the CPU queue length is counted
from the same reply). Memory, paging, disks and network adapters are asked directly; PDH counters
are kept only for CPU utility, the GPU and the temperature. The TCP table is read every 2.5 s
while someone is looking. A widget reads only what it shows, and between two readings only the
gauges that move are redrawn. The tray sleeps until something changes. Command lines and working directories are read once per dev-tool process and
refreshed every 30 s. When nobody is looking, sampling slows to every 10 s, the slow-changing
parts are refreshed less often and the service runs in Windows' efficiency mode. The service is
localhost-only, rejects foreign Host headers, and POSTs need an `X-Sentio` header.

## Data

`%USERPROFILE%\.sentio\`: `history\YYYY-MM-DD.jsonl` (one line per minute, kept 14 days),
`events.jsonl` (findings starting and ending), `digests\`, `usage.json` (AI spend) and
`sentio.log`. Nothing needs cleaning by hand: history and digests
older than **Keep history (days)** are deleted at start and once a day, and the event log is halved
when it passes 2 MB.
