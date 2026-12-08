#!/usr/bin/env python3
"""Generate golden hex fixtures for KZ-SIM-1.

This is an independent encoder written against the dictionary format, not
against the Rust code, so the Rust decoder is checked against a second
implementation. It reads fixtures/kz-sim-1.flightzen with the standard
library only (Python 3.11+) and writes, next to it:

  packets/nominal.hex           one of each TM packet, two cycles
  packets/nominal.expected.tsv  every expected decoded value
  packets/faults.hex            CRC_FAIL, SEQ_GAP, LEN_MISMATCH, UNKNOWN_PACKET
  packets/faults.expected.tsv   expected anomalies per packet
  packets/commands.hex          a few telecommands
  packets/commands.expected.tsv expected decoded arguments
  frames/nominal.hex            the nominal TM stream in ASM + TM frames
  frames/faults.hex             frame FECF failure and a VC frame-count gap
  frames/faults.expected.tsv    expected frame-level anomalies and packets

Everything is deterministic: rerunning produces identical files.
"""
import pathlib
import struct
import sys
import tomllib
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
DICT = ROOT / "kz-sim-1.flightzen"
EPOCH_2000_NS = 15340 * 86400 * 10**9  # 1958-01-01 -> 2000-01-01, TAI
COARSE0 = 850_000_000  # onboard seconds since 2000-01-01 TAI (Dec 2026)


def crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


assert crc16(b"123456789") == 0x29B1


def bits_of(ty: str) -> int:
    return {"f32": 32, "f64": 64}.get(ty) or int(ty[1:])


def write_bits(buf: bytearray, offset: int, width: int, value: int) -> None:
    for i in range(width):
        bit = (value >> (width - 1 - i)) & 1
        pos = offset + i
        if bit:
            buf[pos // 8] |= 0x80 >> (pos % 8)
        else:
            buf[pos // 8] &= ~(0x80 >> (pos % 8)) & 0xFF


def to_unsigned(ty: str, raw) -> int:
    if ty == "f32":
        return struct.unpack(">I", struct.pack(">f", raw))[0]
    if ty == "f64":
        return struct.unpack(">Q", struct.pack(">d", raw))[0]
    n = bits_of(ty)
    return raw & ((1 << n) - 1)


def put(buf, offset, ty, endian, raw):
    n = bits_of(ty)
    v = to_unsigned(ty, raw)
    if endian == "little" and n > 8:
        assert offset % 8 == 0 and n % 8 == 0
        v = int.from_bytes(v.to_bytes(n // 8, "big"), "little")
    write_bits(buf, offset, n, v)


# --- calibration, mirroring the dictionary semantics -------------------------

def resolve(d, cal):
    if cal is None:
        return None
    if isinstance(cal, str):
        for c in d.get("calibration", []):
            if c["name"] == cal:
                return c
        raise KeyError(cal)
    return cal


def apply(cal, raw: float) -> float:
    if cal["kind"] == "poly":
        acc = 0.0
        for c in reversed(cal["coeffs"]):
            acc = acc * raw + float(c)
        return acc
    pts = [(float(a), float(b)) for a, b in cal["points"]]
    n = len(pts)
    if n == 1:
        return pts[0][1]
    i = 0
    while i + 2 < n and raw > pts[i + 1][0]:
        i += 1
    (x0, y0), (x1, y1) = pts[i], pts[i + 1]
    return y0 if x1 == x0 else y0 + (raw - x0) * (y1 - y0) / (x1 - x0)


def invert(cal, eng: float) -> float:
    if cal["kind"] == "poly":
        c = [float(x) for x in cal["coeffs"]] + [0.0, 0.0]
        assert all(x == 0 for x in c[2:]), "only linear polys are inverted"
        return (eng - c[0]) / c[1]
    pts = [(float(a), float(b)) for a, b in cal["points"]]
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        if min(y0, y1) <= eng <= max(y0, y1):
            return x0 + (eng - y0) * (x1 - x0) / (y1 - y0)
    raise ValueError(eng)


def limit_state(limits, eng):
    if not limits:
        return ""
    if "alarm" in limits:
        lo, hi = limits["alarm"]
        if eng < lo:
            return "ALARM_LOW"
        if eng > hi:
            return "ALARM_HIGH"
    if "warn" in limits:
        lo, hi = limits["warn"]
        if eng < lo:
            return "WARN_LOW"
        if eng > hi:
            return "WARN_HIGH"
    return "NOMINAL"


def seed(name: str, cycle: int) -> int:
    return zlib.crc32(f"{name}/{cycle}".encode())


def choose_raw(d, f, cycle):
    """A deterministic, plausible raw value for a field."""
    ty = f["type"]
    s = seed(f["name"], cycle)
    if "enum" in f:
        keys = sorted(int(k, 0) for k in f["enum"])
        # Nominal-looking states: the second entry (ON, NOMINAL, VALID...)
        # in cycle 0, the first in cycle 1.
        return keys[min(1 - cycle % 2, len(keys) - 1)]
    cal = resolve(d, f.get("calibration"))
    limits = f.get("limits") or f.get("range")
    if ty in ("f32", "f64"):
        v = ((s % 2001) - 1000) / 4096.0  # exactly representable
        if f["name"].startswith("att_q"):
            v = [0.5, -0.5, 0.5, 0.5][int(f["name"][-1]) - 1] * (1 if cycle == 0 else -1)
        if f["name"] == "pointing_error" or f["name"] == "est_covariance":
            v = abs(v) / 8
        return v
    if limits:
        band = limits["warn"] if isinstance(limits, dict) and "warn" in limits else (
            limits if isinstance(limits, list) else limits["alarm"])
        lo, hi = float(band[0]), float(band[1])
        frac = (s % 1000) / 1000.0
        eng = lo + (hi - lo) * (0.25 + 0.5 * frac)
        raw = round(invert(cal, eng)) if cal else round(eng)
    else:
        n = bits_of(ty)
        span = min(1 << n, 1 << 20)
        raw = s % span
        if ty.startswith("i"):
            raw -= span // 2
    n = bits_of(ty)
    lo, hi = ((-(1 << (n - 1)), (1 << (n - 1)) - 1) if ty.startswith("i") else (0, (1 << n) - 1))
    return max(lo, min(hi, raw))


def fmt_eng(x):
    return repr(float(x))


def secondary_tm(svc, sub, counter, coarse, fine):
    return bytes([0x20, svc, sub]) + counter.to_bytes(2, "big") + (0).to_bytes(2, "big") + \
        coarse.to_bytes(4, "big") + fine.to_bytes(2, "big")


def space_packet(apid, tc, sec, seq, data):
    w0 = (tc << 12) | (int(sec) << 11) | apid
    w1 = (3 << 14) | (seq & 0x3FFF)
    return w0.to_bytes(2, "big") + w1.to_bytes(2, "big") + (len(data) - 1).to_bytes(2, "big") + data


def build_tm(d, pk, cycle, seq, counter):
    user = bytearray(pk["length_bytes"])
    rows = []
    for f in pk["field"]:
        raw = choose_raw(d, f, cycle)
        put(user, f["offset_bits"], f["type"], f.get("endianness", d["mission"]["endianness"]), raw)
        cal = resolve(d, f.get("calibration"))
        state = f.get("enum", {}).get(str(raw), "") if "enum" in f else ""
        if cal:
            eng = apply(cal, float(raw))
        elif "enum" in f:
            eng = None
        else:
            eng = float(raw)
        lim = limit_state(f.get("limits"), eng) if eng is not None else ""
        rows.append((f["name"], raw, eng, state, lim))
    coarse, fine = COARSE0 + cycle * 10 + counter, 0x8000 * (cycle % 2)
    body = secondary_tm(pk["service"], pk["subservice"], counter, coarse, fine) + bytes(user)
    pkt = space_packet(pk["apid"], 0, True, seq, body + b"\0\0")
    pkt = pkt[:-2] + crc16(pkt[:-2]).to_bytes(2, "big")
    tai = EPOCH_2000_NS + coarse * 10**9 + fine * 10**9 // 65536
    return pkt, rows, tai


def raw_str(raw):
    return repr(float(raw)) if isinstance(raw, float) else str(raw)


def emit_hex(path, chunks):
    lines = []
    for comment, b in chunks:
        lines.append(f"# {comment}")
        h = b.hex()
        for i in range(0, len(h), 64):
            lines.append(" ".join(h[j:j + 2] for j in range(i, min(i + 64, len(h)), 2)))
    path.write_text("\n".join(lines) + "\n")


def main():
    d = tomllib.loads(DICT.read_text())
    out_p = ROOT / "packets"
    out_f = ROOT / "frames"
    out_p.mkdir(exist_ok=True)
    out_f.mkdir(exist_ok=True)

    # --- nominal TM ----------------------------------------------------------
    chunks, tsv = [], ["# index\tpacket\tapid\tseq\tonboard_tai_ns\tparam\traw\teng\tstate\tlimit"]
    tm_packets = []
    idx = 0
    for cycle in range(2):
        for k, pk in enumerate(d["packet"]):
            seq = cycle  # each APID counts 0, 1
            pkt, rows, tai = build_tm(d, pk, cycle, seq, k)
            chunks.append((f"[{idx}] {pk['name']} apid=0x{pk['apid']:03X} seq={seq}", pkt))
            tm_packets.append(pkt)
            for name, raw, eng, state, lim in rows:
                tsv.append("\t".join([str(idx), pk["name"], str(pk["apid"]), str(seq), str(tai), name,
                                      raw_str(raw), "" if eng is None else fmt_eng(eng), state, lim]))
            idx += 1
    emit_hex(out_p / "nominal.hex", chunks)
    (out_p / "nominal.expected.tsv").write_text("\n".join(tsv) + "\n")

    # --- faults --------------------------------------------------------------
    eps = d["packet"][0]
    obc = next(p for p in d["packet"] if p["name"] == "OBC_HK")
    f_chunks, f_tsv = [], ["# index\tapid\tseq\tanomalies"]
    p0, _, _ = build_tm(d, eps, 0, 0, 0)
    f_chunks.append(("[0] EPS_HK seq=0 clean", p0)); f_tsv.append("0\t100\t0\t")
    p1, _, _ = build_tm(d, eps, 1, 1, 1)
    p1 = bytearray(p1); p1[30] ^= 0x10  # bit flip in user data
    f_chunks.append(("[1] EPS_HK seq=1 bit flip -> CRC_FAIL", bytes(p1))); f_tsv.append("1\t100\t1\tCRC_FAIL")
    p2, _, _ = build_tm(d, eps, 0, 5, 2)
    f_chunks.append(("[2] EPS_HK seq=5 -> SEQ_GAP (3 missing)", p2)); f_tsv.append("2\t100\t5\tSEQ_GAP")
    p3, _, _ = build_tm(d, obc, 0, 0, 3)
    short = bytearray(p3[:-6]); short[4:6] = (len(short) - 7).to_bytes(2, "big")
    short = bytes(short[:-2]) + crc16(bytes(short[:-2])).to_bytes(2, "big")
    f_chunks.append(("[3] OBC_HK truncated by 4 octets -> LEN_MISMATCH", short))
    f_tsv.append("3\t102\t0\tLEN_MISMATCH,FIELD_OUT_OF_BOUNDS")
    p4 = space_packet(0x123, 0, False, 0, b"\x01\x02\x03\x04")
    f_chunks.append(("[4] APID 0x123 not in dictionary -> UNKNOWN_PACKET", p4)); f_tsv.append("4\t291\t0\tUNKNOWN_PACKET")
    emit_hex(out_p / "faults.hex", f_chunks)
    (out_p / "faults.expected.tsv").write_text("\n".join(f_tsv) + "\n")

    # --- commands --------------------------------------------------------------
    c_chunks, c_tsv = [], ["# index\tcommand\tparam\traw\teng\tstate"]
    for i, name in enumerate(["PING", "EPS_SWITCH_ON", "ADCS_SET_RW_SPEED", "PL_CAPTURE", "TCS_SET_SETPOINT"]):
        c = next(x for x in d["command"] if x["name"] == name)
        args = c.get("arg", [])
        nbits = max((a["offset_bits"] + bits_of(a["type"]) for a in args), default=0)
        user = bytearray((nbits + 7) // 8)
        for a in args:
            cal = resolve(d, a.get("calibration"))
            if "enum" in a:
                raw = sorted(int(k, 0) for k in a["enum"])[-1]
            elif "default" in a:
                raw = round(invert(cal, a["default"])) if cal else int(a["default"])
            elif "range" in a:
                raw = round(invert(cal, a["range"][1])) if cal else int(a["range"][1])
            else:
                raw = 42
            if a["type"] in ("f32", "f64"):
                raw = float(raw)
            put(user, a["offset_bits"], a["type"], a.get("endianness", "big"), raw)
            state = a["enum"].get(str(raw), "") if "enum" in a else ""
            eng = apply(cal, float(raw)) if cal else (None if "enum" in a else float(raw))
            c_tsv.append("\t".join([str(i), name, a["name"], raw_str(raw), "" if eng is None else fmt_eng(eng), state]))
        sec = bytes([0x2F, c["service"], c["subservice"], 0x00, 0x01])
        data = sec + bytes(user)
        c_chunks.append((f"[{i}] {name}", space_packet(c["apid"], 1, True, i, data)))
        if not args:
            c_tsv.append(f"{i}\t{name}\t\t\t\t")
    emit_hex(out_p / "commands.hex", c_chunks)
    (out_p / "commands.expected.tsv").write_text("\n".join(c_tsv) + "\n")

    # --- frames ----------------------------------------------------------------
    cfg = d["mission"]["tm_frame"]
    flen = cfg["length"]
    data_len = flen - 6 - 4 - 2
    scid = d["mission"]["spacecraft_id"]

    def idle(n):
        # Idle packet of exactly n >= 7 octets.
        return space_packet(0x7FF, 0, False, 0, b"\x55" * (n - 6))

    def frames_from(stream, vcid=0, start_count=0):
        out, pos, count = [], 0, start_count
        starts = set()
        p = 0
        while p < len(stream):
            starts.add(p)
            p += 6 + int.from_bytes(stream[p + 4:p + 6], "big") + 1
        while pos < len(stream):
            chunk = stream[pos:pos + data_len]
            fhp = next((s - pos for s in sorted(starts) if pos <= s < pos + data_len), 0x7FF)
            if len(chunk) < data_len:
                pad = data_len - len(chunk)
                chunk = chunk + (idle(pad) if pad >= 7 else b"\x55" * pad)
                if fhp == 0x7FF and pad >= 7:
                    fhp = data_len - pad
            w0 = (scid << 4) | (vcid << 1) | 1
            w2 = (3 << 11) | fhp
            hdr = w0.to_bytes(2, "big") + bytes([count & 0xFF, count & 0xFF]) + w2.to_bytes(2, "big")
            body = hdr + chunk + (0).to_bytes(4, "big")
            out.append(body + crc16(body).to_bytes(2, "big"))
            pos += data_len
            count += 1
        return out

    stream = b"".join(tm_packets)
    frs = frames_from(stream)
    emit_hex(out_f / "nominal.hex", [(f"frame {i} (ASM + {flen} octets)", bytes.fromhex("1ACFFC1D") + f)
                                     for i, f in enumerate(frs)])
    # faults: corrupt FECF of frame 1, drop frame 3 (VC count gap).
    bad = [bytearray(f) for f in frs]
    bad[1][40] ^= 0x01
    kept = [(i, f) for i, f in enumerate(bad) if i != 3]
    emit_hex(out_f / "faults.hex", [(f"frame {i}" + (" (corrupted)" if i == 1 else ""),
                                     bytes.fromhex("1ACFFC1D") + bytes(f)) for i, f in kept])
    (out_f / "faults.expected.tsv").write_text(
        "# frame_index (in this file)\tanomaly\n1\tCRC_FAIL\n2\tVC_FRAME_GAP\n3\tVC_FRAME_GAP\n")
    print(f"{len(tm_packets)} TM packets, {len(frs)} frames, {len(tsv) - 1} expected values")


if __name__ == "__main__":
    sys.exit(main())
