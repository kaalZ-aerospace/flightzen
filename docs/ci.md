# Using FlightZen in CI

FlightZen fits into CI as a gate on dictionary changes. `lint` catches overlapping fields, APID collisions, missing units and similar mistakes. `diff` compares a pull request's dictionary with the base branch and fails when a change breaks existing decoders, or when the version bump is too small for the changes. This page covers the GitHub Action, the GitLab CI template and the pre-commit hooks; all three run the same `flightzen` commands.

## GitHub Actions

```yaml
# .github/workflows/dictionary.yml
name: Dictionary
on: pull_request
jobs:
  flightzen:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0          # diff needs the base revision
      - uses: dtolnay/rust-toolchain@stable
      - uses: kaalZ-aerospace/flightzen@<release tag>
        with:
          dictionaries: dict/*.flightzen
```

Findings appear as annotations on the dictionary lines in the pull request, and the job summary shows the full `lint` and `diff` reports.

| Input | Default | Meaning |
| :--- | :--- | :--- |
| `dictionaries` | (required) | Paths or globs, separated by spaces or new lines; `**` works |
| `diff` | `true` | Compare each dictionary with its version at `base-ref` |
| `base-ref` | PR base, or previous commit on push | Revision to compare against; diff is skipped if there is none or the file is new |
| `allow-breaking` | `false` | Accept breaking changes when the version has a major bump |
| `version-check` | `true` | Fail when the version bump is too small for the changes |
| `deny-warnings` | `false` | Fail on lint warnings too |
| `version` | `latest` | Release tag to run (e.g. `v0.2.0`); prebuilt binaries are downloaded when available |

Output `result` is `pass` or `fail`. The action first tries to download the
prebuilt binary for the runner's OS/arch from the release matching `version`
(checksum-verified when the `.sha256` asset exists), and falls back to building
`flightzen` from its own source with cargo — which is why a Rust toolchain is
still recommended. Either way the result is cached per version.

## GitLab CI

```yaml
# .gitlab-ci.yml
include:
  - remote: https://raw.githubusercontent.com/kaalZ-aerospace/flightzen/main/ci/gitlab-ci.yml

flightzen:
  extends: .flightzen
  variables:
    FLIGHTZEN_DICTIONARIES: "dict/*.flightzen"
```

In merge requests the job diffs against the merge base, and findings appear in the merge request's Code Quality widget. Variables: `FLIGHTZEN_DICTIONARIES`, `FLIGHTZEN_LINT_ARGS` (for example `--deny-warnings`), `FLIGHTZEN_DIFF_ARGS` (for example `--allow-breaking`) and `FLIGHTZEN_INSTALL_ARGS` (which source `cargo install` uses; pin a release tag here).

> ⚠️ The script has been verified inside the `rust:1` image the template declares (lint, diff against a merge-base SHA, merged Code Quality report), but not yet on a real GitLab runner.

## pre-commit

```yaml
# .pre-commit-config.yaml
repos:
  - repo: https://github.com/kaalZ-aerospace/flightzen
    rev: <release tag>
    hooks:
      - id: flightzen-lint
      - id: flightzen-fmt        # or flightzen-fmt-fix to rewrite files
```

The first run builds `flightzen` with cargo, so Rust must be installed.

> The hooks are verified through the `pre-commit` tool itself: `lint` fails on findings, `fmt` reports non-canonical files and `fmt-fix` rewrites them.

## Any other CI

The same output formats work anywhere:

| Command | Use |
| :--- | :--- |
| `flightzen lint dict/*.flightzen` | Exit 1 on errors (`--deny-warnings`: on warnings too) |
| `flightzen diff old.flightzen new.flightzen` | Exit 1 on breaking or under-versioned changes |
| `--format github` | GitHub Actions annotations, pointing at the dictionary line |
| `--format gitlab` | GitLab Code Quality report (JSON) |
| `--format json` | Machine-readable findings for anything else |

Get the old version with `git show "$BASE:dict/mission.flightzen" > old.flightzen`.

## Related

- [Dictionary format](dictionary-format.md)
- [Importing existing definitions](importing.md)
- [Generating code](codegen.md)
