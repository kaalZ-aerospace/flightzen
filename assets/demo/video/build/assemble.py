#!/usr/bin/env python3
"""Assemble the FlightZen 'Sixteen Bits' demo video.

Inputs (resolved automatically):
  frames   ~/Downloads/demo-flightZen/frames  (branded/ overrides when present)
  caps     assets/demo/video/cap-*.png
  VO       ~/Downloads/demo-flightZen/VO/vo-01..07.mp3
  brand    HQ repo assets/brand/png/flightzen/
  music    assets/demo/video/music.mp3  (optional — ducked under VO)

Output   assets/demo/video/flightzen-demo.mp4  (1920x1080 @30fps, ~3:18)

Timeline: 8 groups; hard cuts inside a group (VO keeps flowing), 0.6s
crossfades between groups. Scene durations were cut on VO sentence
boundaries measured with ffmpeg silencedetect. This ffmpeg has no
libass/drawtext, so captions are pre-rendered PNG strips overlaid
with enable=between(t,a,b).
"""
import os, subprocess, sys
from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.abspath(__file__))
VID = os.path.dirname(ROOT)                       # assets/demo/video
DL = os.path.expanduser("~/Downloads/demo-flightZen")
BRANDED = os.path.join(VID, "branded")
HQ = os.path.expanduser("~/apps/kaalZ-space/assets/brand/png/flightzen")
FONT = os.path.expanduser("~/Library/Fonts/JetBrainsMono-VariableFont_wght.ttf")
OUT = os.path.join(VID, "flightzen-demo.mp4")
MUSIC = os.path.join(VID, "music.mp3")
CAPDIR = f"{ROOT}/caps"

W, H, FPS, TR = 1920, 1080, 30, 0.6
ORANGE, GREY = (255, 77, 26), (154, 164, 178)

# ---------------------------------------------------------------- cards
def text_center(d, y, txt, size, color):
    f = ImageFont.truetype(FONT, size)
    box = d.textbbox((0, 0), txt, font=f)
    d.text(((W - (box[2] - box[0])) / 2, y), txt, font=f, fill=color)

def make_cards():
    logo = Image.open(f"{HQ}/flightzen-logo-dark@2x.png").convert("RGBA")

    im = Image.new("RGB", (W, H), (10, 10, 12)); d = ImageDraw.Draw(im)
    lg = logo.resize((780, int(780 * logo.height / logo.width)), Image.LANCZOS)
    im.paste(lg, ((W - lg.width) // 2, H // 2 - lg.height // 2 - 30), lg)
    im.save(f"{ROOT}/card-intro.png")

    im = Image.new("RGB", (W, H), (10, 10, 12)); d = ImageDraw.Draw(im)
    lg = logo.resize((900, int(900 * logo.height / logo.width)), Image.LANCZOS)
    im.paste(lg, ((W - lg.width) // 2, H // 2 - lg.height // 2 - 60), lg)
    text_center(d, H // 2 + 150, "github.com/kaalZ-aerospace/flightzen",
                24, ORANGE)
    text_center(d, H // 2 + 200, "Open source  ·  Apache-2.0", 20, GREY)
    im.save(f"{ROOT}/card-end.png")

    wm = logo.resize((210, int(210 * logo.height / logo.width)), Image.LANCZOS)
    wm.save(f"{ROOT}/wm.png")

def frame(name):
    for p in (f"{BRANDED}/{name}.png", f"{BRANDED}/{name.upper()}.png",
              f"{DL}/frames/{name}.png", f"{DL}/frames/{name.upper()}.png"):
        if os.path.exists(p):
            return p
    sys.exit(f"missing frame {name}")

# ------------------------------------------------------------- timeline
# (image-or-card, duration s, ken-burns mode)
GROUPS = [
    [("card-intro", 2.5,  "still")],
    [(frame("frame1"), 9.8,  "in"),
     (frame("frame2"), 18.28 + 1.6, "out")],
    [(frame("frame3"), 7.9,  "in"),
     (frame("frame4"), 11.7 + 1.6, "out")],
    [(frame("frame5"), 9.0,  "in"),
     (frame("frame6"), 16.92 + 1.6, "in")],
    [(f"{VID}/cap-01-diff.png", 10.46, "cap"),
     (f"{VID}/cap-02-diff-zoom.png", 6.32, "cap"),
     (frame("frame9"), 11.78 + 1.6, "in")],
    [(f"{VID}/cap-03-lint.png", 14.81, "cap"),
     (f"{VID}/cap-04-explain.png", 4.07, "cap"),
     (f"{VID}/cap-05-decode.png", 4.2, "cap"),
     (f"{VID}/cap-06-decode-anomalies.png", 6.88, "cap"),
     (frame("frame12"), 12.48, "in"),
     (frame("frame13"), 7.88 + 1.6, "out")],
    [(frame("frame14"), 7.25, "in"),
     (frame("frame15"), 8.22, "in"),
     (frame("frame16"), 7.81 + 1.6, "out")],
    [(frame("frame17"), 16.5, "out"),
     ("card-end", 7.5, "still")],
]
VO_AT_GROUP = {1: "vo-01", 2: "vo-02", 3: "vo-03", 4: "vo-04",
               5: "vo-05", 6: "vo-06", 7: "vo-07"}

# caption cues per group: (vo-local start, end, [lines])
CUES = {
    1: [(0.0, 6.5,  ["In September 1999, NASA's Mars Climate Orbiter", "burned up in the Martian sky."]),
        (6.5, 11.4, ["Three hundred and twenty-seven million dollars — gone."]),
        (11.4, 17.6, ["The cause wasn't a broken engine, or a software bug."]),
        (17.6, 24.2, ["It was a data dictionary — one team's numbers meant pounds,", "the other's meant newtons."]),
        (24.2, 28.0, ["A tiny definition error, invisible for nine months —", "right up until it couldn't be fixed."])],
    2: [(0.0, 7.9,  ["Meet Reena — flight software lead on a six-person CubeSat team.", "Launch is in twelve days."]),
        (7.9, 19.6, ["Her spacecraft speaks in packets — thousands of bytes home every orbit.", "Every single bit is defined in one document: the packet dictionary."])],
    3: [(0.0, 5.6,  ["Most teams keep that dictionary in a spreadsheet.", "Reena's was on version twenty-three."]),
        (5.6, 11.2, ["Final. …Actually final."]),
        (11.2, 16.5, ["Last night a teammate updated it — and moved one field", "sixteen bits to the left. Nobody noticed."]),
        (16.5, 18.5, ["Spreadsheets never do."]),
        (18.5, 25.9, ["On most missions you find out in orbit — when the battery", "telemetry reads garbage and nobody knows why."])],
    4: [(0.0, 3.3,  ["But this team keeps their dictionary as code."]),
        (3.3, 10.4, ["So the moment that change opened a pull request,", "FlightZen's CI gate said no."]),
        (10.4, 16.8, ["BREAKING — battery state-of-charge moved", "from bit forty-eight to bit thirty-two."]),
        (16.8, 20.3, ["In orbit, that's dead batteries and silence."]),
        (20.3, 25.0, ["Here? It's a thirty-second fix — and a cup of coffee."]),
        (25.0, 28.5, ["Caught on the ground — where mistakes are cheap."])],
    5: [(0.0, 3.9,  ["FlightZen is the toolkit behind that moment."]),
        (3.9, 14.8, ["It lints your dictionary for what spreadsheets can't see —", "overlapping fields, colliding addresses, impossible lengths, missing units."]),
        (14.8, 18.9, ["Paste it any hex, and it explains every bit."]),
        (18.9, 30.0, ["Feed it real telemetry and it decodes every packet —", "flagging CRC failures and sequence gaps in place."]),
        (30.0, 42.4, ["It imports what you already have — spreadsheets, XTCE,", "cFS EDS, F Prime, even the C headers your firmware compiles."]),
        (42.4, 50.3, ["And it generates the decoder your flight code actually flies —", "bit-for-bit identical, on every machine, every time."])],
    6: [(0.0, 7.2, ["Twelve days later, the rocket cleared the tower."]),
        (7.2, 15.0, ["First beacon came in at oh-nine-forty.", "Every byte landed where the dictionary said it should."]),
        (15.0, 20.0, ["No alarms. No two-AM war room."]),
        (20.0, 23.7, ["Reena finished her coffee while it was still hot.", "That is what calm sounds like."])],
    7: [(0.0, 5.75, ["FlightZen — spacecraft packet dictionaries as code."]),
        (5.75, 11.7, ["Lint it.  Diff it.  Gate it in CI."]),
        (11.7, 16.5, ["Catch it on the ground —", "so nothing surprises you in orbit."])],
}
# story overlays: (group, vo-local start, end, edge, y, lines)
OVERLAYS = [
    (3, 0.6, 8.4,  "left",  110, ["ICD_FINAL_v23_ACTUALLY_FINAL(2).xlsx"]),
    (3, 10.2, 22.0, "right", 170, ['Dev · 2:14 AM', '"merged the icd update"']),
]

# --------------------------------------------------- caption PNG strips
def caption_png(lines, path, mono_size=30, pad_x=22, pad_y=12,
                color=(244, 246, 248), box=(12, 14, 18, 200), edge=None):
    f = ImageFont.truetype(FONT, mono_size)
    widths, lh = [], mono_size + 14
    for ln in lines:
        b = ImageDraw.Draw(Image.new("RGB", (8, 8))).textbbox((0, 0), ln, font=f)
        widths.append(b[2] - b[0])
    bw = max(widths) + pad_x * 2
    bh = lh * len(lines) + pad_y * 2 - 14
    im = Image.new("RGBA", (W, bh + 40), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    if edge == "left":
        x0, anchor = 70, "l"
    elif edge == "right":
        x0, anchor = W - 60 - bw, "r"
    else:
        x0, anchor = (W - bw) // 2, "c"
    d.rounded_rectangle([x0, 20, x0 + bw, 20 + bh], radius=10, fill=box)
    for i, ln in enumerate(lines):
        b = d.textbbox((0, 0), ln, font=f)
        lw = b[2] - b[0]
        tx = x0 + pad_x if anchor == "l" else \
            x0 + bw - pad_x - lw if anchor == "r" else \
            x0 + (bw - lw) // 2
        d.text((tx, 20 + pad_y + i * lh - 4), ln, font=f, fill=color)
    im.save(path)
    return im.height

def make_caption_pngs(gstart):
    os.makedirs(CAPDIR, exist_ok=True)
    items = []   # (path, t_start, t_end, y_off)
    idx = 0
    for g, cues in CUES.items():
        for a, b, lines in cues:
            p = f"{CAPDIR}/cap-{idx:02d}.png"
            h = caption_png(lines, p)
            items.append((p, gstart[g] + a, gstart[g] + b, H - h - 60))
            idx += 1
    for g, a, b, edge, cy, lines in OVERLAYS:
        p = f"{CAPDIR}/ov-{idx:02d}.png"
        caption_png(lines, p, mono_size=32, box=(12, 14, 18, 210), edge=edge)
        items.append((p, gstart[g] + a, gstart[g] + b, cy, 0, True))
        idx += 1
    return items


def make_srt(gstart):
    lines, i = [], 1
    for g in sorted(CUES):
        for a, b, txt in CUES[g]:
            s, e = gstart[g] + a, gstart[g] + b
            lines.append(f"{i}\n{_ts(s)} --> {_ts(e)}\n"
                         + "\n".join(txt) + "\n")
            i += 1
    with open(f"{VID}/flightzen-demo.srt", "w") as f:
        f.write("\n".join(lines))


def _ts(t):
    h = int(t // 3600); m = int((t % 3600) // 60)
    s = int(t % 60); ms = int(round((t - int(t)) * 1000))
    return f"{h:02d}:{m:02d}:{s:02d},{ms:03d}"

# ---------------------------------------------------------------- build
def main():
    make_cards()

    glen = [sum(d for _, d, _ in g) for g in GROUPS]
    gstart = [0.0]
    for g in range(1, len(glen)):
        gstart.append(gstart[-1] + glen[g - 1] - TR)

    # if music.mp3 is longer than the cut, hold the end card until it ends
    mdur = None
    if os.path.exists(MUSIC):
        mdur = float(subprocess.check_output(
            ["ffprobe", "-v", "error", "-show_entries", "format=duration",
             "-of", "csv=p=0", MUSIC]).strip())
        delta = mdur - (gstart[-1] + glen[-1])
        if delta > 0:
            img, d, m = GROUPS[-1][-1]
            GROUPS[-1][-1] = (img, d + delta + 0.2, m)
            glen[-1] += delta + 0.2

    caps = make_caption_pngs(gstart)
    make_srt(gstart)
    nocaps = os.environ.get("NOCAPS") == "1"

    inputs, filters, labels = [], [], []
    n = 0
    for group in GROUPS:
        for img, dur, mode in group:
            path = f"{ROOT}/{img}.png" if img.startswith("card-") else img
            inputs += ["-i", path]
            D = int(dur * FPS)
            z = {"in": f"1.02+0.10*on/{D}",
                 "out": f"1.12-0.10*on/{D}",
                 "cap": f"1.0+0.05*on/{D}"}.get(mode, "1.001")
            filters.append(
                f"[{n}:v]scale=3840:-2:flags=lanczos,zoompan=z='{z}'"
                f":x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d={D}"
                f":s={W}x{H}:fps={FPS},format=yuv420p,setsar=1[sg{n}]")
            labels.append(n); n += 1
    gi = 0
    for g, group in enumerate(GROUPS):
        if len(group) == 1:
            filters.append(f"[sg{labels[gi]}]copy[cg{g}]")
        else:
            ins = "".join(f"[sg{labels[gi + k]}]" for k in range(len(group)))
            filters.append(f"{ins}concat=n={len(group)}:v=1:a=0[cg{g}]")
        filters.append(f"[cg{g}]settb=AVTB,fps={FPS}[g{g}]")
        gi += len(group)
    prev = "g0"
    for g in range(1, len(GROUPS)):
        out = f"x{g}" if g < len(GROUPS) - 1 else "xv"
        filters.append(f"[{prev}][g{g}]xfade=transition=fade:duration={TR}"
                       f":offset={gstart[g]:.3f}[{out}]")
        prev = out
    # watermark (hidden on intro/end cards)
    inputs += ["-i", f"{ROOT}/wm.png"]; wm = n; n += 1
    wm_start, wm_end = gstart[1], gstart[7] + 16.5
    filters.append(
        f"[{wm}:v]format=rgba,colorchannelmixer=aa=0.82[wmk]"
        f";[xv][wmk]overlay=W-w-44:34:enable='between(t,{wm_start:.2f},{wm_end:.2f})'[xw]")

    # caption strip overlays (story overlays kept even in NOCAPS cuts)
    prevv = "xw"
    for i, item in enumerate(caps):
        p, a, b, y = item[0], item[1], item[2], item[3]
        x = item[4] if len(item) > 4 else 0
        is_overlay = len(item) > 5 and item[5]
        if nocaps and not is_overlay:
            continue
        inputs += ["-i", p]; ci = n; n += 1
        out = f"xc{i}"
        filters.append(f"[{prevv}][{ci}:v]overlay={x}:{y}"
                       f":enable='between(t,{a:.2f},{b:.2f})'[{out}]")
        prevv = out
    total = gstart[-1] + glen[-1]
    if mdur:
        filters.append(f"[{prevv}]fade=t=out:st={total - 1.6:.2f}:d=1.5[fv]")
        prevv = "fv"
    filters.append(f"[{prevv}]format=yuv420p[vfin]")

    # audio: VO clips delayed to their group starts
    ains, vlabels = [], []
    for g, vo in VO_AT_GROUP.items():
        inputs += ["-i", f"{DL}/VO/{vo}.mp3"]; n += 1
        ms = int((gstart[g] + 0.12) * 1000)
        ains.append(f"[{n-1}:a]aresample=48000,adelay={ms}|{ms}[a{g}]")
        vlabels.append(f"[a{g}]")
    filters.append(";".join(ains))
    if os.path.exists(MUSIC):
        inputs += ["-i", MUSIC]; n += 1
        fout = max(0.0, mdur - 4.0)
        filters.append(
            "".join(vlabels) + f"amix=inputs={len(vlabels)}:normalize=0[vo]"
            f";[{n-1}:a]aresample=48000,volume=0.42,"
            f"afade=t=in:d=1.5,afade=t=out:st={fout:.2f}:d=4[mus]"
            ";[mus][vo]sidechaincompress=threshold=0.02:ratio=8:"
            "attack=250:release=1200:makeup=1[md]"
            ";[vo][md]amix=inputs=2:normalize=0[aout]")
    else:
        filters.append("".join(vlabels) +
                       f"amix=inputs={len(vlabels)}:normalize=0[aout]")

    cmd = ["ffmpeg", "-y", *inputs,
           "-filter_complex", ";".join(filters),
           "-map", "[vfin]", "-map", "[aout]",
           "-c:v", "libx264", "-preset", "medium", "-crf", "18",
           "-r", str(FPS), "-c:a", "aac", "-b:a", "192k",
           "-movflags", "+faststart",
           OUT.replace(".mp4", "-nocc.mp4") if nocaps else OUT]
    with open(f"{ROOT}/assemble-cmd.txt", "w") as f:
        f.write(" ".join(cmd))
    print(f"duration ~{gstart[-1] + glen[-1]:.1f}s  "
          f"music={'yes' if os.path.exists(MUSIC) else 'no'}  caps={len(caps)}")
    subprocess.run(cmd, check=True)

if __name__ == "__main__":
    main()
