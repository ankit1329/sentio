# Guide

## The tray icon

Its core shows the state of the PC: mint is calm, amber busy, tangerine strained, rose critical. It
flashes briefly when something turns critical. Click it for the popup, right-click for the menu.

## The popup

Open it from the tray, with **Ctrl+Alt+S** (you can change that) or with `sentio popup`. Click a
tile to list what is using it. The list groups by:

* **App**: all of Chrome, WSL or the Rust toolchain as one line
* **Project**: the git repo or worktree a process works in, with everything it started
* **Process**: `node · vite`, `python · pytest`

Alerts and rows open the dashboard. **Clicks open the dashboard** in Settings turns that off.

## The widget

Turn it on in Settings, from the tray menu or with `sentio widget on`.

| Design | Shows |
|---|---|
| Strip | The state and the numbers in one line |
| Two rows | The same in two lines |
| Rings | A gauge around each icon |
| Trace | Recent history as small graphs |
| Bars | A small meter beside each number |
| Headline | What is going on, in words |
| Mark | Just the logo, its core coloured by state |
| Card | Everything, for the desktop (a strip on the taskbar) |

All but Mark have a vertical version too.

* **Move** it by dragging. On the taskbar it shrinks to fit and stays on top, even while Start is open.
* **Resize** it by pulling an end (longer) or a side (bigger), or with Ctrl + wheel.
* **Right-click** it for its menu, where you can also lock it.
* **Rest the pointer** on it to open the popup, which closes when you move away unless you click.

Settings has the rest: what hover and click do, background, opacity, font, text size, colours, a
theme of its own, click-through, and hiding in full screen. When the chosen stats do not fit, the
widget uses more lines, then smaller text, and at last shows how many are left out ("+3").

## About the numbers

* **RAM or committed?** RAM is the physical memory in use, as in Task Manager; the PC slows down
  when it is nearly full. Committed is all the memory Windows has promised to apps, backed by RAM
  plus the page file; at its limit apps fail or crash. Sentio shows RAM and warns about both.
* **Temperatures** come from Windows' own sensor and the drive itself. A PC that does not report
  one shows "–". Fan speed and per-core temperatures would need an administrator driver.
* **Video memory** is the card's own on a dedicated GPU. Integrated graphics borrow RAM, so the
  same memory is also part of the RAM figure.

## Settings

Tray menu › Settings. Changes apply at once; only the port and the tray switch need a restart.
**Data updates every** covers the widget, popup and dashboard alike. **Motion** turns animations
down or off, and Windows' own animation switch counts as well.

Settings are kept in `%USERPROFILE%\.sentio\config.json`. Old history cleans itself up.

## AI

Off until you turn it on in Settings › AI. It needs your own key from Anthropic, which bills you
directly; the monthly budget in Settings ($5 to begin with) is a hard stop. [Privacy](../PRIVACY.md)
lists what is sent.

* Ask for an explanation of the whole PC or of one resource
* Rest the pointer on a tile or row to have it explained
* Get one by itself when something turns critical
* Have a digest of the day, or the hour, written

The first time, Sentio tries a few models on six questions about your PC (about $0.30) and keeps
the cheapest that answers well. Choosing a model yourself skips that choice for good.

## Command line

After `sentio-cli.exe install` the command is `sentio`; without it, use `.\sentio-cli.exe`.

| Command | What it does |
|---|---|
| `sentio` / `sentio popup` | Open the popup, starting Sentio if needed |
| `sentio dashboard` | Open the dashboard |
| `sentio widget [on\|off\|reset]` | Show or hide the widget, or put it back in its corner |
| `sentio top [--mode app\|project\|process] [--top N] [--json]` | What is using the machine now; works without the service too |
| `sentio insight [overall\|cpu\|memory\|io\|gpu\|faults\|handles\|net] [--fresh]` | AI's view of what matters now |
| `sentio digest [day\|hour] [--date YYYY-MM-DD] [--generate]` | Usage over the period; `--generate` has AI write it up |
| `sentio ai-check [--yes] [--apply]` | Find the cheapest AI model that still answers well |
| `sentio status` | What Sentio itself costs |
| `sentio start` / `stop` / `restart` | Control the service |
| `sentio install [--no-autostart]` / `uninstall [--purge]` | For your user only, no administrator needed |
