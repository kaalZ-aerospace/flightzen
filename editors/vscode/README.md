# FlightZen for VS Code

Syntax highlighting, lint diagnostics, canonical formatting and the
generated data book for `.flightzen` dictionaries. All intelligence lives
in the `flightzen` binary — the extension is a thin shell over it, so what
the editor reports is exactly what CI reports.

## Features

- **Diagnostics on open and save** — every `lint` finding as a squiggle at
  the line its path resolves to (`FZ0xx` as the diagnostic code), errors
  and warnings at their real severity.
- **Format Document** — `flightzen fmt` canonical form, applied to the
  whole buffer (unsaved changes are formatted too, via a temp file).
- **`FlightZen: Open Data Book`** — renders `flightzen book` for the
  current dictionary into a Markdown preview.
- **Syntax highlighting** for sections, keys, strings, types, numbers,
  booleans and comments.

## Requirements

The `flightzen` CLI on PATH (`cargo install --path crates/flightzen` from
a checkout, or the release binary). No other dependencies.

## Settings

| Setting | Default | Description |
|---|---|---|
| `flightzen.path` | `flightzen` | Path to the binary, or a name on PATH. |
| `flightzen.lint.denyWarnings` | `false` | Report warnings like errors (passes `--deny-warnings`). |

## Running from source

```console
$ cd editors/vscode
$ code --extensionDevelopmentPath=$PWD     # launches an Extension Development Host
```

or package a `.vsix` with `npx @vscode/vsce package` and install it via
*Extensions: Install from VSIX…*. There is no build step — the extension
is plain JavaScript against the `vscode` API.
