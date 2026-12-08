# Security policy

## Reporting a vulnerability

Please **do not open a public issue** for a security problem.

- Use GitHub's private vulnerability reporting: the **Security** tab of this repository, then **Report a vulnerability**.
- Or email `team@theproduct.city`.

Include the FlightZen version, the command or API you used, and an input that reproduces the problem. Use synthetic or sanitised data only: never send real ICDs, captures or export-controlled material. We will acknowledge your report, keep you updated while we fix it, and credit you in the release notes unless you prefer otherwise.

## Supported versions

| Version | Supported |
| :--- | :--- |
| 0.1.x | ✅ |
| < 0.1 | ❌ |

## Scope

FlightZen parses untrusted bytes and dictionaries, so these are in scope:

- Panics, crashes, hangs or unbounded memory use on malformed packets, frames, hex, dictionaries or spreadsheet ICDs.
- Out-of-bounds reads or wrong results that let a crafted input hide or misreport data (for example a CRC check that can be bypassed).
- Problems in the WASM playground that let a crafted input run code or read data outside the page.

Out of scope: issues in third-party dependencies that do not affect FlightZen, and denial of service that needs an input far larger than any real packet or dictionary.
