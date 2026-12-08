## What and why

<!-- One or two sentences. Link the issue if there is one. -->

## Checklist

- [ ] `cargo test --workspace --all-features` passes
- [ ] `cargo fmt --all --check` passes
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes
- [ ] New parsing code has a property test or fuzz coverage (parsers never panic)
- [ ] `CHANGELOG.md` updated for anything users will notice
- [ ] Docs updated (`README.md`, `docs/dictionary-format.md`) if behaviour or format changed
- [ ] **No real data:** fixtures and examples are synthetic; no real ICDs, captures, secrets or export-controlled material
- [ ] No replay, verdict or storage logic (out of scope for this repository)

By submitting this pull request, I agree that my contribution is licensed under Apache-2.0 (see CONTRIBUTING.md).
