# Security

Found a vulnerability? Please report it privately with
[GitHub's private reporting](https://github.com/ankit1329/sentio/security/advisories/new), not in a
public issue. Only the latest release gets fixes.

## How Sentio is built to be safe

* It runs as you, without administrator rights and without a driver.
* The dashboard listens on `127.0.0.1` only. Requests with a foreign `Host` are refused, and
  anything that changes something needs a header that other websites cannot send.
* It never ends, pauses or changes other programs.
* API keys are kept in Windows Credential Manager.
