<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="brand/svg/lockup-horizontal-on-dark.svg">
  <img src="brand/svg/lockup-horizontal-on-light.svg" alt="Sentio" height="72">
</picture>

### Know what your PC is busy with

A tiny system monitor for Windows: a taskbar widget, a glass popup and a full dashboard,
for about 0.05% CPU and 10 MB of RAM.

[![Download](https://img.shields.io/github/v/release/ankit1329/sentio?label=download&color=8C7BFF)](https://github.com/ankit1329/sentio/releases/latest)
[![CI](https://github.com/ankit1329/sentio/actions/workflows/ci.yml/badge.svg)](https://github.com/ankit1329/sentio/actions/workflows/ci.yml)
![Windows 11](https://img.shields.io/badge/Windows-11-6BE4FF)
![No telemetry](https://img.shields.io/badge/telemetry-none-3EE6B0)
[![Free for personal use](https://img.shields.io/badge/free-for%20personal%20use-E07BFF)](LICENSE.md)

[Download](https://github.com/ankit1329/sentio/releases/latest) · [Guide](docs/guide.md) · [How it works](docs/how-it-works.md) · [Privacy](PRIVACY.md)

<img src="docs/images/hero.png" alt="Sentio's dashboard, popup and taskbar widget">

</div>

## Why Sentio

Most monitors tell you the CPU is at 90%. Sentio tells you **what is doing it**: the 24 Chrome
processes as one line, the build in *that* repo, the dev server you forgot last Tuesday.

- **See it at a glance.** The tray icon changes colour as your PC goes from calm to critical.
- **Click for the answer.** Usage by app, by project or by process, one tile per resource.
- **Warned in time.** Memory limits, slow disks, throttling, leaks, runaway processes and idle dev servers.
- **Ask, if you like.** Optional AI explains it in a sentence, with your own key. Off by default.
- **Private.** No account, no telemetry, no administrator rights, no driver.

## A widget that fits your taskbar

Eight designs, horizontal or vertical. Drag it anywhere, drop it on the taskbar, resize it, lock
it, or let clicks pass through. Hover or click to open the popup.

<img src="docs/images/widgets.png" alt="The widget's designs: Rings, Trace, Bars, Strip, Two rows, Headline, Card and Mark">

## 27 stats, and you choose which

| | |
|---|---|
| **Processor** | Use, temperature, clock speed, busiest core, waiting work |
| **Memory** | RAM in use, committed memory, paging |
| **Graphics** | GPU use, video memory |
| **Disk** | Read and write speed, activity, response time, free space, drive temperature |
| **Network** | Download, upload, open connections |
| **Power** | Battery, battery power, time left |
| **System** | Busiest app, processes, threads, handles, time since restart |

Pick a set for the popup and another for the widget, in any order, updated every 100 ms to 5 s.

## 15 themes

Some change the colours; others change the shapes, outlines and type as well.

<img src="docs/images/themes.png" alt="The popup in the Sentio Night, Paper, Neon, Terminal and Sakura themes">

## Light enough to forget

| | CPU, as Task Manager counts it | Share of one core |
|---|---|---|
| Tray icon only | about 0.02% | 0.3% |
| Widget with CPU, temperature, RAM and GPU, every second | about 0.05% | 0.6–0.9% |
| Popup open | about 0.2% | 3% |

With that widget, Sentio takes about 10 MB of RAM. It is one small native program: no web view, no
background services, and nothing is drawn unless a number changes.

<sub>Measured on a busy 14-thread laptop with about 480 processes. Faster updates and animated
gauges cost more: six animated gauges with GPU take about 2% of one core.</sub>

## Get it

1. Download the zip from the [latest release](https://github.com/ankit1329/sentio/releases/latest) and unpack it.
2. Start **Sentio.exe**. The icon appears in the tray; **Ctrl+Alt+S** opens the popup.
3. To keep it, run `.\sentio-cli.exe install` in that folder. It adds Sentio to the Start menu, to
   your PATH and to sign-in, for your user only.

The program is not signed yet, so Windows may say it does not know it: choose **More info › Run
anyway**, or build it yourself with `cargo build --release`.

`sentio uninstall --purge` removes everything again.

## The dashboard

History, the busiest apps for every resource, listening ports and a daily digest, in your browser
and only on your PC.

<img src="docs/images/dashboard.png" alt="The dashboard">

There is a command line too: `sentio top` shows what is using the machine right now. See the
[guide](docs/guide.md#command-line).

## Licence

Free for personal use, with credit to the owner. Not for companies, and not for resale: see the
[licence](LICENSE.md). The source is here to read and to change for yourself, but Sentio is not
open source. Want to use it at work? [Open an issue](https://github.com/ankit1329/sentio/issues).

Found a problem or missing something? [Tell us](https://github.com/ankit1329/sentio/issues/new/choose).

<sub>Pictures show a made-up PC. Theme palettes after Tokyo Night, Catppuccin, Dracula, Nord and GitHub.
Windows is a trademark of Microsoft.</sub>
