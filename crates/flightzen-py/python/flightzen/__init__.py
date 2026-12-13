"""FlightZen: spacecraft packet dictionaries as code.

Lint, decode, diff and explain CCSDS space packets and TM frames — the same
``no_std`` Rust core the ``flightzen`` CLI uses, returning plain dicts.

    >>> import flightzen
    >>> flightzen.lint("mission.flightzen")
    []
    >>> rows = flightzen.decode("mission.flightzen", hex_text)
    >>> rows[0]["values"]["batt_voltage"]["eng"]
    7.21

Sources may be dictionary text, a path (``str`` or ``pathlib.Path``) or a
:class:`Dictionary` returned by :func:`load`. Packet data may be hex text
(same rules as the CLI: whitespace and ``#`` comments ignored) or bytes.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Optional, Union

from . import flightzen_native as _native
from .flightzen_native import Dictionary

__version__ = _native.version().split()[1]
__all__ = [
    "Dictionary",
    "load",
    "lint",
    "lint_fails",
    "decode",
    "decode_has_anomalies",
    "diff",
    "explain",
    "fmt",
    "gen",
    "rules",
]

_Source = Union[str, os.PathLike, Dictionary]
_Data = Union[str, bytes, bytearray, memoryview]


def _source(src: _Source) -> Union[str, Dictionary]:
    """Normalise a dictionary source: text, path or a parsed Dictionary."""
    if isinstance(src, Dictionary):
        return src
    if isinstance(src, os.PathLike):
        return Path(src).read_text(encoding="utf-8")
    if isinstance(src, str):
        # A short single-line string that exists on disk is a path; anything
        # else is dictionary text.
        if "\n" not in src and len(src) < 4096 and os.path.exists(src):
            return Path(src).read_text(encoding="utf-8")
        return src
    raise TypeError(f"expected dict text, a path or flightzen.Dictionary, got {type(src).__name__}")


def _data(data: _Data):
    """Hex text or a bytes buffer; memoryview becomes bytes."""
    if isinstance(data, memoryview):
        return data.tobytes()
    if isinstance(data, (str, bytes, bytearray)):
        return data
    raise TypeError(f"expected hex text or bytes, got {type(data).__name__}")


def _jsonl(text: str) -> list:
    return [json.loads(line) for line in text.splitlines() if line.strip()]


def load(source: _Source) -> Dictionary:
    """Parse a dictionary once and reuse it across lint/decode/diff calls."""
    src = _source(source)
    return src if isinstance(src, Dictionary) else Dictionary(src)


def lint(source: _Source, *, file: Optional[str] = None) -> list:
    """Lint findings as a list of dicts — the ``lint --format json`` lines.

    ``file`` labels findings like the CLI does when several files are linted
    together.
    """
    return _jsonl(_native.lint_jsonl(_source(source), file))


def lint_fails(source: _Source, *, deny_warnings: bool = False) -> bool:
    """True when ``flightzen lint`` would exit non-zero for this dictionary."""
    return _native.lint_fails(_source(source), deny_warnings)


def decode(
    dictionary: _Source,
    data: _Data,
    *,
    frames: bool = False,
    keep_idle: bool = False,
    format: str = "jsonl",
) -> Union[list, str]:
    """Decode packet or TM-frame bytes. Returns one dict per JSONL event;
    ``format="csv"`` returns raw CSV text like ``decode --format csv``."""
    out = _native.decode(_source(dictionary), _data(data), format, frames, keep_idle)
    return out if format == "csv" else _jsonl(out)


def decode_has_anomalies(
    dictionary: _Source, data: _Data, *, frames: bool = False, keep_idle: bool = False
) -> bool:
    """True when ``decode --fail-on-anomaly`` would exit non-zero."""
    return _native.decode_has_anomalies(_source(dictionary), _data(data), frames, keep_idle)


def diff(
    old: _Source,
    new: _Source,
    *,
    allow_breaking: bool = False,
    no_version_check: bool = False,
) -> dict:
    """Diff two dictionaries — the same verdict object as ``diff --format json``."""
    return json.loads(_native.diff_json(_source(old), _source(new), allow_breaking, no_version_check))


def explain(
    data: _Data,
    dictionary: Optional[_Source] = None,
    *,
    mode: str = "auto",
    format: str = "json",
) -> Union[dict, str]:
    """Bit-by-bit explanation of packet/frame bytes. ``format="json"`` gives
    the report dict; ``"text"`` gives the CLI's rendered text."""
    src = None if dictionary is None else _source(dictionary)
    out = _native.explain(_data(data), src, format, mode)
    return out if format == "text" else json.loads(out)


def fmt(text: str) -> str:
    """Canonical form of dictionary text (``flightzen fmt``)."""
    return _native.fmt(text)


def gen(dictionary: _Source, target: str) -> str:
    """Generate code — ``target`` is ``"c"``, ``"python"`` or ``"xtce"``."""
    return _native.gen(_source(dictionary), target)


def rules() -> dict:
    """The lint code list: ``{code: one-line description}``."""
    return json.loads(_native.rules())
