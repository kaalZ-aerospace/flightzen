//! The generated C header stays inside the documented safety subset in
//! `docs/misra.md`: C99, header-only, `static inline` functions over
//! `<stddef.h>`/`<stdint.h>`/`<string.h>` — no heap, no `goto`, no unions,
//! no function pointers, no recursion, no mutable globals, no VLAs, no I/O,
//! bounded loops only, and defined behaviour where C leaves it loose
//! (saturating `expr` arithmetic instead of signed overflow).
//!
//! Two mechanical checks pin that claim on every parity-corpus dictionary
//! plus the KZ-SIM-1 fixture (the corpus spans every generated construct —
//! bit get/put, endianness swap, sign extension, calibration polynomials and
//! tables, enums, variable members, conditionals, derived members, commands):
//!
//! 1. a source audit — the emitted text is scanned for banned constructs;
//! 2. a compile — each header builds alone under the guardrail warning set.
//!
//! `docs_are_the_flags` keeps the document honest: every flag this test
//! compiles with must be documented there, so a user running the documented
//! command runs exactly the CI check. Extending the generator with a new
//! construct means updating this file and the document together.

mod common;

use common::{have, scratch};
use flightzen_core::codegen::c;
use flightzen_core::dict;
use std::process::Command;

/// Every generated construct lives in at least one of these dictionaries.
const DICTS: &[(&str, &str)] = &[
    (
        "kz-sim-1",
        include_str!("../../../fixtures/kz-sim-1.flightzen"),
    ),
    (
        "kz",
        include_str!("../../../fixtures/parity/kz/dict.flightzen"),
    ),
    (
        "endian-mix",
        include_str!("../../../fixtures/parity/endian-mix/dict.flightzen"),
    ),
    (
        "id-match",
        include_str!("../../../fixtures/parity/id-match/dict.flightzen"),
    ),
    (
        "arrays",
        include_str!("../../../fixtures/parity/arrays/dict.flightzen"),
    ),
    (
        "varlen",
        include_str!("../../../fixtures/parity/varlen/dict.flightzen"),
    ),
    (
        "cond",
        include_str!("../../../fixtures/parity/cond/dict.flightzen"),
    ),
    (
        "derived",
        include_str!("../../../fixtures/parity/derived/dict.flightzen"),
    ),
];

/// The guardrail warning set, documented in `docs/misra.md`.
const FLAGS: &[&str] = &[
    "-std=c99",
    "-pedantic",
    "-Wall",
    "-Wextra",
    "-Werror",
    "-Wvla",
    "-Wconversion",
    "-Wsign-conversion",
    "-Wshadow",
    "-Wundef",
    "-Wstrict-prototypes",
    "-Wold-style-definition",
    "-Wmissing-prototypes",
    "-Wcast-qual",
    "-Wcast-align",
    "-Waggregate-return",
    "-Wwrite-strings",
    "-ffp-contract=off",
];

/// Headers the emitted code may include — nothing else.
const ALLOWED_INCLUDES: &[&str] = &["<stddef.h>", "<stdint.h>", "<string.h>"];

/// Identifiers that must never appear. These are keywords (a member cannot
/// legally be named `union`) or libc names with hostile semantics (`errno`
/// is a macro — a field with that name would expand inside the struct).
const BANNED_TOKENS: &[&str] = &[
    // unstructured control flow and non-local exits
    "goto", "setjmp", "longjmp", // type-punning and lifetime hazards
    "union", "register", "volatile", "asm", "auto", "wchar_t",
    // error state — callers get return codes instead
    "errno", // stdio's typedef (a member named FILE is asking for collisions)
    "FILE",
];

/// Library calls that must never appear — a member *named* `time` is fine,
/// a call `time(...)` is not. Checked as `name` followed by `(`.
const BANNED_CALLS: &[&str] = &[
    // dynamic memory
    "malloc",
    "calloc",
    "realloc",
    "free",
    "alloca",
    "strdup",
    // process and host interaction
    "exit",
    "abort",
    "system",
    "atexit",
    "fork",
    "execl",
    "execlp",
    "execv",
    "execve",
    "execvp",
    "signal",
    "raise",
    "getenv",
    "putenv",
    // threads and atomics
    "pthread_create",
    "thrd_create",
    "mtx_init",
    // stdio and host filesystem
    "printf",
    "fprintf",
    "sprintf",
    "snprintf",
    "vprintf",
    "scanf",
    "sscanf",
    "fscanf",
    "gets",
    "puts",
    "putchar",
    "getchar",
    "fopen",
    "fclose",
    "fread",
    "fwrite",
    "fgets",
    "fputs",
    "remove",
    "rename",
    "tmpfile",
    "tmpnam",
    // time and locale
    "time",
    "ctime",
    "gmtime",
    "localtime",
    "difftime",
    "mktime",
    "clock",
    "setlocale",
    // assertions (callers get return codes instead)
    "assert",
];

fn generated() -> Vec<(&'static str, String)> {
    DICTS
        .iter()
        .map(|(name, src)| (*name, c::generate(&dict::from_str(src).unwrap())))
        .collect()
}

/// Strip `/* */` and `//` comments so a user's field description can never
/// false-positive against the token scan.
fn code_only(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 2;
        } else if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

/// `(text, end)` per identifier-shaped token, so a call check can look at
/// what follows the token without re-searching.
fn tokens(code: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let b = code.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((&code[start..i], i));
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn no_banned_constructs() {
    for (name, header) in generated() {
        let code = code_only(&header);

        // includes are allow-listed; other directives are the include guard
        for line in code.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("#include") {
                let inc = rest.trim();
                assert!(
                    ALLOWED_INCLUDES.contains(&inc),
                    "{name}: include {inc} is outside the subset"
                );
            } else if let Some(d) = line.trim_start().strip_prefix('#') {
                let head = d.split_whitespace().next().unwrap_or("");
                assert!(
                    matches!(head, "define" | "ifndef" | "endif"),
                    "{name}: directive #{head} is outside the subset"
                );
            }
        }

        let toks = tokens(&code);
        let set: std::collections::BTreeSet<&str> = toks.iter().map(|(t, _)| *t).collect();
        for &b in BANNED_TOKENS {
            assert!(!set.contains(b), "{name}: banned construct `{b}`");
        }
        for &(t, end) in &toks {
            if BANNED_CALLS.contains(&t) {
                assert!(
                    !code[end..].trim_start().starts_with('('),
                    "{name}: banned call `{t}(`"
                );
            }
        }

        // function pointers: `(*name)(` — a `(*name)[` array pointer is fine
        let bytes = code.as_bytes();
        let mut i = 0;
        while let Some(p) = code[i..].find("(*") {
            let p = i + p;
            let mut j = p + 2;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b')' {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                assert!(
                    j >= bytes.len() || bytes[j] == b'[',
                    "{name}: function pointer near byte {p}"
                );
            }
            i = p + 2;
        }

        // recursion: a function's own name never appears in its body
        let mut rest = code.as_str();
        while let Some(p) = rest.find("static inline") {
            rest = &rest[p + "static inline".len()..];
            let Some(open) = rest.find('(') else { break };
            let sig = &rest[..open];
            let fname = sig
                .split_whitespace()
                .last()
                .unwrap_or("")
                .trim_start_matches('*');
            assert!(!fname.is_empty(), "{name}: unparsable `static inline`");
            let body_start = rest.find('{').unwrap_or(rest.len());
            let mut depth = 0i32;
            let mut end = body_start;
            for (k, ch) in rest[body_start..].char_indices() {
                if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                    if depth == 0 {
                        end = body_start + k;
                        break;
                    }
                }
            }
            let body = &rest[body_start..end];
            assert!(
                !tokens(body).iter().any(|(t, _)| *t == fname),
                "{name}: `{fname}` is recursive"
            );
            rest = &rest[end..];
        }
    }
}

#[test]
fn compiles_under_guardrail_flags() {
    if !have("cc", "--version") {
        eprintln!("skipped: no `cc` on PATH");
        return;
    }
    let dir = scratch("c_subset");
    for (name, header) in generated() {
        let guard = name.replace('-', "_");
        let h = dir.join(format!("{guard}.h"));
        std::fs::write(&h, &header).unwrap();
        let tu = dir.join(format!("{guard}.c"));
        std::fs::write(&tu, format!("#include \"{guard}.h\"\n")).unwrap();
        let out = Command::new("cc")
            .args(FLAGS)
            .arg("-c")
            .arg(&tu)
            .arg("-o")
            .arg(dir.join(format!("{guard}.o")))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: guardrail compile failed\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn docs_are_the_flags() {
    let doc = include_str!("../../../docs/misra.md");
    for f in FLAGS {
        assert!(doc.contains(f), "docs/misra.md does not document `{f}`");
    }
    for h in ALLOWED_INCLUDES {
        assert!(doc.contains(h), "docs/misra.md does not allowlist `{h}`");
    }
    // Deliberate exclusions are documented with their reason.
    for excluded in ["-Wfloat-equal", "-Wpadded"] {
        assert!(
            doc.contains(excluded),
            "docs/misra.md does not explain excluding `{excluded}`"
        );
    }
}
