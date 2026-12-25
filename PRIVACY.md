# Privacy

Sentio has no account, no telemetry, no ads and no update check. With AI off, which is how it
comes, it sends nothing over the internet.

## What stays on your PC

Everything Sentio measures. It keeps this in `%USERPROFILE%\.sentio`:

| What | Kept for |
|---|---|
| Readings per minute, with the names of the busiest apps and projects | 14 days (you choose) |
| Alerts that started and ended | the newest 2 MB or so |
| Digests | as long as the readings |
| Settings, AI spending, a small log | until you delete them |

The dashboard is a web page served by Sentio on `127.0.0.1`: only your own PC can open it.

## What the optional AI sends

Only if you turn AI on in Settings and give it a key. Sentio then sends Anthropic, the AI provider:

* readings: CPU, memory, disk, GPU, network, temperature, battery and their recent trend
* the names of the apps using the most, the tool a program is running (`node · vite`), and the
  names of your project folders and git worktrees
* open alerts and the ports your programs listen on

It never sends file contents, window titles, full command lines, addresses you visit, or your
Windows user name. Their use of the data falls under [Anthropic's terms](https://www.anthropic.com/legal/commercial-terms)
and your agreement with them. Your key is kept in Windows Credential Manager, not in a file.

It sends something when you ask a question, rest the pointer on a tile or row, or when something
turns critical, once a day for the digest, and once to find the best model for your PC. The automatic
ones have their own switches, and a monthly budget stops everything.

## Removing everything

`sentio uninstall --purge` deletes the program, its data and the saved key.
