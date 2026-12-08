#!/usr/bin/env bash
# Runs inside the FlightZen GitHub Action (action.yml). Inputs arrive as FZ_*
# environment variables; nothing from them is evaluated as shell code.
set -o pipefail
shopt -s nullglob
shopt -s globstar 2>/dev/null || true  # bash 3 (macOS /bin/bash) has no **

export PATH="$FZ_BIN:$PATH"
summary="${GITHUB_STEP_SUMMARY:-/dev/null}"
fail=0

files=()
while IFS= read -r pattern; do
  [ -z "$pattern" ] && continue
  matches=($pattern)
  if [ ${#matches[@]} -eq 0 ]; then
    echo "::error title=FlightZen::no file matches \`$pattern\`"
    fail=1
  fi
  files+=("${matches[@]}")
done < <(tr ' ' '\n' <<<"$FZ_DICTIONARIES")

if [ ${#files[@]} -eq 0 ]; then
  echo "::error title=FlightZen::no dictionaries to check"
  echo "result=fail" >>"$GITHUB_OUTPUT"
  exit 1
fi

lint_args=()
[ "$FZ_DENY_WARNINGS" = "true" ] && lint_args+=(--deny-warnings)

echo "## FlightZen" >>"$summary"
echo '### Lint' >>"$summary"
flightzen lint "${files[@]}" "${lint_args[@]}" --format github
lint_rc=$?
{
  echo '```text'
  flightzen lint "${files[@]}" "${lint_args[@]}" 2>&1
  echo '```'
} >>"$summary"
[ $lint_rc -ne 0 ] && fail=1

base="$FZ_BASE_REF"
if [ "$FZ_DIFF" = "true" ] && [ -n "$base" ] && [ "$base" != "0000000000000000000000000000000000000000" ]; then
  if ! git cat-file -e "$base^{commit}" 2>/dev/null; then
    git fetch --quiet --no-tags --depth=1 origin "$base" || true
  fi
  if ! git cat-file -e "$base^{commit}" 2>/dev/null; then
    echo "::warning title=FlightZen::base revision $base not available; diff skipped (use actions/checkout with fetch-depth: 0)"
  else
    echo "### Diff against \`${base:0:12}\`" >>"$summary"
    diff_args=()
    [ "$FZ_ALLOW_BREAKING" = "true" ] && diff_args+=(--allow-breaking)
    [ "$FZ_VERSION_CHECK" = "true" ] || diff_args+=(--no-version-check)
    old="$(mktemp)"
    for f in "${files[@]}"; do
      if ! git show "$base:./$f" >"$old" 2>/dev/null; then
        echo "\`$f\`: new dictionary, nothing to compare" >>"$summary"
        continue
      fi
      flightzen diff "$old" "$f" "${diff_args[@]}" --format github
      rc=$?
      {
        echo "\`$f\`"
        echo '```text'
        flightzen diff "$old" "$f" "${diff_args[@]}" 2>&1
        echo '```'
      } >>"$summary"
      [ "$rc" -ne 0 ] && fail=1
    done
    rm -f "$old"
  fi
fi

if [ $fail -ne 0 ]; then
  echo "result=fail" >>"$GITHUB_OUTPUT"
  exit 1
fi
echo "result=pass" >>"$GITHUB_OUTPUT"
