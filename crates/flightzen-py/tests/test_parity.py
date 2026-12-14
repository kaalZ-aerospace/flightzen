"""Parity tests: the Python API returns the same values the CLI prints.

For every fixture the CLI is invoked with ``--format json``/``jsonl``/``csv``
and its stdout is parsed; the Python API must produce equal objects.
"""

import json
import os
import subprocess
from pathlib import Path

import pytest

import flightzen

REPO = Path(__file__).resolve().parents[3]
FIXTURES = REPO / "fixtures"
DICT = FIXTURES / "kz-sim-1.flightzen"
DICT_V1_1 = FIXTURES / "diff" / "kz-sim-1-v1.1.0.flightzen"
DICT_MOVED = FIXTURES / "diff" / "kz-sim-1-moved-field.flightzen"
DICT_MINI = FIXTURES / "diff" / "dogfood-mini.flightzen"
PACKETS_NOMINAL = FIXTURES / "packets" / "nominal.hex"
PACKETS_FAULTS = FIXTURES / "packets" / "faults.hex"
FRAMES_NOMINAL = FIXTURES / "frames" / "nominal.hex"

BIN = os.environ.get("FLIGHTZEN_BIN", str(REPO / "target" / "debug" / "flightzen"))


def cli(*args: str, check: bool = False) -> str:
    r = subprocess.run(
        [BIN, *args],
        capture_output=True,
        text=True,
        encoding="utf-8",  # CLI output is UTF-8 on every platform
        cwd=REPO,
        check=check,
    )
    return r.stdout


def jsonl(text: str) -> list:
    return [json.loads(line) for line in text.splitlines() if line.strip()]


# ---------------------------------------------------------------------------
# lint


def test_lint_clean_matches_cli():
    cli_out = cli("lint", str(DICT), "--format", "json")
    assert jsonl(cli_out) == flightzen.lint(DICT)
    assert flightzen.lint(DICT) == []


def test_lint_findings_match_cli(tmp_path):
    # A dictionary with a real finding: move one field onto another.
    text = DICT.read_text()
    broken = text.replace("offset_bits = 32", "offset_bits = 40", 1)
    bad = tmp_path / "bad.flightzen"
    bad.write_text(broken)
    cli_out = cli("lint", str(bad), "--format", "json")
    cli_lines = jsonl(cli_out)
    py_lines = flightzen.lint(bad)
    assert cli_lines == py_lines
    assert cli_lines and flightzen.lint_fails(bad)
    assert not flightzen.lint_fails(DICT)


def test_lint_multi_file_label_matches_cli():
    cli_out = cli("lint", str(DICT), str(DICT_MINI), "--format", "json")
    py_lines = flightzen.lint(DICT, file=str(DICT)) + flightzen.lint(
        DICT_MINI, file=str(DICT_MINI)
    )
    assert jsonl(cli_out) == py_lines


def test_lint_source_forms():
    text = DICT.read_text()
    d = flightzen.load(DICT)
    assert flightzen.lint(text) == flightzen.lint(DICT) == flightzen.lint(d) == []


# ---------------------------------------------------------------------------
# decode


@pytest.mark.parametrize("packet_file", [PACKETS_NOMINAL, PACKETS_FAULTS])
def test_decode_jsonl_matches_cli(packet_file):
    hex_text = packet_file.read_text()
    cli_out = cli("decode", "--dict", str(DICT), str(packet_file), "--format", "jsonl")
    assert jsonl(cli_out) == flightzen.decode(DICT, hex_text)


def test_decode_csv_matches_cli():
    hex_text = PACKETS_NOMINAL.read_text()
    cli_out = cli("decode", "--dict", str(DICT), str(PACKETS_NOMINAL), "--format", "csv")
    assert cli_out == flightzen.decode(DICT, hex_text, format="csv")


def test_decode_bytes_and_anomalies():
    import re

    hex_text = PACKETS_FAULTS.read_text()
    raw = bytes.fromhex(re.sub(r"#.*", "", hex_text))
    assert flightzen.decode(DICT, raw) == flightzen.decode(DICT, hex_text)
    assert flightzen.decode_has_anomalies(DICT, hex_text)
    assert not flightzen.decode_has_anomalies(DICT, PACKETS_NOMINAL.read_text())


def test_decode_frames_matches_cli():
    hex_text = FRAMES_NOMINAL.read_text()
    cli_out = cli(
        "decode", "--dict", str(DICT), "--frames", str(FRAMES_NOMINAL), "--format", "jsonl"
    )
    assert jsonl(cli_out) == flightzen.decode(DICT, hex_text, frames=True)


# ---------------------------------------------------------------------------
# diff


@pytest.mark.parametrize(
    "other,extra",
    [
        (DICT_V1_1, {}),
        (DICT_MOVED, {}),
        (DICT_MOVED, {"allow_breaking": True}),
        (DICT_MOVED, {"no_version_check": True}),
    ],
)
def test_diff_matches_cli(other, extra):
    flags = [f"--{k.replace('_', '-')}" for k, v in extra.items() if v]
    cli_out = cli("diff", str(DICT), str(other), "--format", "json", *flags)
    assert json.loads(cli_out) == flightzen.diff(DICT, other, **extra)


# ---------------------------------------------------------------------------
# explain


def first_hex_line(packet_file: Path) -> str:
    for line in packet_file.read_text().splitlines():
        line = line.split("#", 1)[0].strip()
        if line:
            return line
    raise AssertionError(f"no hex in {packet_file}")


def test_explain_json_matches_cli():
    hex_text = first_hex_line(PACKETS_NOMINAL)
    cli_out = cli("explain", "--dict", str(DICT), hex_text, "--format", "json")
    assert json.loads(cli_out) == flightzen.explain(hex_text, DICT)


def test_explain_text_matches_cli():
    hex_text = first_hex_line(PACKETS_NOMINAL)
    cli_out = cli("explain", "--dict", str(DICT), hex_text)
    assert cli_out == flightzen.explain(hex_text, DICT, format="text")


def test_explain_no_dict():
    cli_out = cli("explain", "18c8c00000042f11010001", "--format", "json")
    assert json.loads(cli_out) == flightzen.explain("18c8c00000042f11010001")


# ---------------------------------------------------------------------------
# the rest of the surface


def test_fmt_matches_cli():
    cli_out = cli("fmt", str(DICT))
    assert cli_out == flightzen.fmt(DICT.read_text())


@pytest.mark.parametrize("target", ["c", "python", "xtce"])
def test_gen_matches_cli(target):
    cli_out = cli("gen", str(DICT), "--target", target)
    d = flightzen.load(DICT)
    assert cli_out == flightzen.gen(d, target)


def test_rules_cover_cli():
    cli_out = cli("rules")
    cli_rules = dict(line.split(None, 1) for line in cli_out.strip().splitlines())
    assert cli_rules == flightzen.rules()


def test_load_summary():
    d = flightzen.load(DICT)
    s = json.loads(d.summary())
    assert s["packets"] == 8
    assert s["name"] == "KZ-SIM-1"
    assert repr(d).startswith("flightzen.Dictionary(")


def test_version():
    assert flightzen.__version__ and flightzen.__version__ != "0.0.0"


def test_errors_are_value_errors():
    with pytest.raises(ValueError):
        flightzen.lint("not a dictionary [[[")
    with pytest.raises(ValueError):
        flightzen.decode(DICT, "zz not hex")
