# MISRA-friendly C

`flightzen gen --target c` emits a deliberately narrow subset of C99. This
document states the subset, the checks that hold the generator to it, and
exactly what is **not** being claimed.

**FlightZen's generated C is not MISRA-C:2012 certified, and FlightZen is
not a qualified tool.** What follows is a documented, machine-checked
coding subset — the honest version of "MISRA-friendly". A safety programme
that needs certified code still needs a MISRA checker and its own
qualification evidence; this document makes that review short, not
unnecessary.

## The subset

A generated header is C99 or later, header-only, and contains only:

- `static inline` functions and `static const` lookup tables — no
  external linkage, no mutable globals, no state between calls.
- `#include` of `<stddef.h>`, `<stdint.h>`, `<string.h>` only — sizes,
  fixed-width integers, `memcpy`/`memset`. No stdio, no stdlib, no math
  (calibration is arithmetic; float bit-punning goes through `memcpy`, so
  there is no strict-aliasing UB).
- `#define` constants behind an include guard — no other preprocessor
  tricks, no conditional compilation, no macros with arguments.

Absent by construction (scanned for in `tests/c_subset.rs`):

- dynamic memory (`malloc`/`free`/`alloca`) — every bound is compile-time;
- `goto`, `setjmp`/`longjmp`, recursion — every function is straight-line
  or bounded-loop code;
- unions, function pointers, `register`, `volatile`, `auto`, `asm`;
- threads, atomics, signals, `errno`, assertions, host interaction
  (`stdio`, environment, `system`, time, locale) — all failures are return
  codes (`decode`/`encode` return `-1`).

## Bounded behaviour

- Every loop has a bound visible in the source: bit loops run `width`
  (≤ 64) iterations, byte-swap loops `bytes` (≤ 8), the calibration-table
  walk runs at most the point count, member loops at most the declared
  cap. No loop is data-driven beyond a cap.
- Signed overflow is avoided, not assumed: `expr` members evaluate through
  saturating `int64_t` helpers, and a zero divisor makes the member absent
  — no UB, same result on every platform.
- Shifts stay below the operand width; sign extension guards `width < 64`.
- `size_t`/`uint32_t` index arithmetic only; array indexing is always
  `k >> 3` inside a caller-provided buffer of caller-provided length.

## The check

The generator's output compiles clean — as a translation unit on its own —
under:

```sh
cc -std=c99 -pedantic -Wall -Wextra -Werror \
   -Wvla -Wconversion -Wsign-conversion -Wshadow -Wundef \
   -Wstrict-prototypes -Wold-style-definition -Wmissing-prototypes \
   -Wcast-qual -Wcast-align -Waggregate-return -Wwrite-strings \
   -ffp-contract=off \
   -c your_mission.h -o /dev/null   # via a TU that includes it
```

`tests/c_subset.rs` runs exactly these flags (plus the banned-construct
scan) on every parity-corpus dictionary in CI; the flag list above is the
list the test enforces — the test reads this file and fails if they drift.

Two warnings are deliberately *not* in the set:

- `-Wfloat-equal` — the calibration-table interpolator compares table
  x-coordinates with `==` to guard a division. Those values are literal
  constants from the dictionary, not measurements; exact comparison is the
  correct semantics.
- `-Wpadded` — padding inside the generated structs is ABI layout, not a
  defect: `encode` serialises member-wise to bits, so padding bytes never
  reach the wire.

## Caller obligations

The subset is a property of the generated file. Safe use still requires:

- pass a valid `data` pointer and a `len` the buffer actually holds;
- check `decode`/`encode` return codes; honour `<f>_present` flags before
  reading the member;
- zero-initialise a struct before `encode` (unread members are not
  written); `encode` itself clears the span it writes;
- `-ffp-contract=off` (or equivalent) if decoded floats must be
  bit-identical to FlightZen's reference decoder on targets that would
  otherwise fuse multiply-add. IEEE-754 binary64 `double` is assumed.

## What this is not

- Not a MISRA-C:2012 compliance claim. No rule-by-rule matrix is offered;
  run a MISRA checker if your programme requires one — the subset is
  chosen so that review is boring.
- Not tool qualification. The generated code carries no evidence for
  DO-178C/ECSS tool qualification; treat it as handwritten code you must
  still review.
- Not a promise about *your* translation unit. Driver code, wrappers and
  build flags are outside the boundary.
