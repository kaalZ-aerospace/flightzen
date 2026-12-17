#!/usr/bin/env python3
"""Render real `flightzen` CLI output as 1920x1080 terminal-window PNGs
for the demo video. Run from the repo root:

    python3 assets/demo/video/render_terminal.py

Writes cap-*.png files into assets/demo/video/.
"""

import re
import subprocess
from PIL import Image, ImageDraw, ImageFilter, ImageFont

REPO = "/Users/ganesha/apps/flightzen"
BIN = f"{REPO}/target/release/flightzen"
OUT_DIR = f"{REPO}/assets/demo/video"
FONT_PATH = "/Users/ganesha/Library/Fonts/JetBrainsMono-VariableFont_wght.ttf"
WORDMARK = ("/Users/ganesha/apps/kaalZ-space/assets/brand/png/flightzen/"
            "flightzen-wordmark-dark@2x.png")

W, H = 1920, 1080
BG_TOP, BG_BOT = (10, 10, 11), (17, 19, 22)
WIN_BG = (17, 19, 22, 255)
TITLE_BG = (26, 29, 33, 255)
BORDER = (42, 46, 54, 255)

INK = (201, 206, 214)      # default output
WHITE = (255, 255, 255)    # commands, headers
DIM = (138, 143, 152)      # muted
ORANGE = (255, 77, 26)     # prompt, accents
RED = (255, 90, 78)        # breaking / fail
GREEN = (46, 189, 133)     # ok / nominal
WARN = (242, 184, 75)      # anomaly codes

FONT_CACHE = {}


def font(size, bold=False):
    key = (size, bold)
    if key not in FONT_CACHE:
        f = ImageFont.truetype(FONT_PATH, size)
        try:
            f.set_variation_by_name("Bold" if bold else "Regular")
        except Exception:
            pass
        FONT_CACHE[key] = f
    return FONT_CACHE[key]


def run(cmd):
    return subprocess.run(cmd, cwd=REPO, shell=True, capture_output=True,
                          text=True).stdout.rstrip("\n")


# ---------- line stylers: (line) -> list of (text, color, bold) runs ----------

def sty_default(line):
    return [(line, INK, False)]


def sty_diff(line):
    if line.startswith("BREAKING") or line.startswith("FAIL"):
        m = re.match(r"(BREAKING|FAIL:)(.*)", line)
        return [(m.group(1), RED, True), (m.group(2), RED, False)]
    if "(FAIL)" in line or "not allowed" in line:
        return [(line, RED, False)]
    return sty_default(line)


def sty_lint(line):
    if line.startswith("ok:"):
        return [("ok:", GREEN, True), (line[3:], GREEN, False)]
    return sty_default(line)


def sty_explain(line):
    if not line.startswith(" "):
        return [(line, WHITE, True)]
    # dim the bit-offset and raw-bits columns, keep names/values in ink
    m = re.match(r"^(\s*[\d-]+\s+\S+)(.*)$", line)
    if m:
        return [(m.group(1), DIM, False), (m.group(2), INK, False)]
    return sty_default(line)


CODE_RE = re.compile(r'"code":"[^"]+"')
ANOM_RE = re.compile(r'\{"code":"[^"]+"(?:,"[^"]+":("?[0-9A-Fa-fx]+"?))*?\}')
LIM_RE = re.compile(r'"limit":"NOMINAL"|"state":"[A-Z_]+"')


def sty_c(line):
    s = line.strip()
    if s.startswith("/*") or s.startswith("*") or s.endswith("*/"):
        return [(line, DIM, False)]
    if s.startswith("#"):
        m = re.match(r"(#\w+\s+)(.*)", s)
        lead = line[: len(line) - len(s)]
        return [(lead + m.group(1), ORANGE, False), (m.group(2), INK, False)]
    return sty_default(line)


def sty_toml(line):
    s = line.strip()
    if s.startswith("#"):
        return [(line, DIM, False)]
    if s.startswith("["):
        m = re.match(r"(\[+[^\]]+\]+)(.*)", s)
        lead = line[: len(line) - len(s)]
        return [(lead + m.group(1), ORANGE, True), (m.group(2), INK, False)]
    m = re.match(r"([^=]+)(=)(.*)", line)
    if m:
        val = m.group(3)
        vcol = GREEN if '"' in val else INK
        return [(m.group(1), WHITE, False), (m.group(2), DIM, False),
                (val, vcol, False)]
    return sty_default(line)


def sty_jsonl(line):
    """per-char style map; anomaly objects warn, limits/states green."""
    spans = []
    for m in ANOM_RE.finditer(line):
        spans.append((m.start(), m.end(), WARN, True))
    for m in LIM_RE.finditer(line):
        spans.append((m.start(), m.end(), GREEN, False))
    runs, i, n = [], 0, len(line)
    while i < n:
        hit = next((s for s in spans if s[0] == i), None)
        if hit:
            runs.append((line[hit[0]:hit[1]], hit[2], hit[3]))
            i = hit[1]
        else:
            j = min((s[0] for s in spans if s[0] > i), default=n)
            runs.append((line[i:j], INK, False))
            i = j
    return [r for r in runs if r[0]]


# ---------- renderer ----------

def rounded(draw, box, r, **kw):
    draw.rounded_rectangle(box, radius=r, **kw)


def render(name, cmd, output_lines, styler, font_size=24, cols=None,
           pad_x=36, pad_y=26, max_rows=None):
    f = font(font_size)
    fb = font(font_size, bold=True)
    cw = f.getlength("M")
    lh = int(font_size * 1.45)

    # wrap output into display rows (list of runs)
    disp_rows = []
    avail_cols = cols
    if avail_cols is None:
        avail_cols = max(len(l) for l in output_lines) + 2

    def wrap_runs(runs):
        rows, cur, col = [], [], 0
        for text, color, bold in runs:
            for ch in text:
                if col >= avail_cols:
                    rows.append(cur)
                    cur, col = [], 0
                cur.append((ch, color, bold))
                col += 1
        rows.append(cur)
        return rows

    # prompt line: "$" orange + command white
    disp_rows += wrap_runs([("$ ", ORANGE, True), (cmd, WHITE, True)])
    for ln in output_lines:
        disp_rows += wrap_runs(styler(ln))
    if max_rows:
        disp_rows = disp_rows[:max_rows]

    win_w = int((avail_cols * cw) + pad_x * 2)
    win_h = int(46 + pad_y * 2 + len(disp_rows) * lh) + 42
    x0 = (W - win_w) // 2
    y0 = (H - win_h) // 2

    img = Image.new("RGB", (W, H))
    d = ImageDraw.Draw(img)
    for y in range(H):  # vertical gradient backdrop
        t = y / H
        d.line([(0, y), (W, y)], fill=tuple(
            int(BG_TOP[i] + (BG_BOT[i] - BG_TOP[i]) * t) for i in range(3)))

    shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow)
    rounded(sd, [x0 + 6, y0 + 22, x0 + win_w + 6, y0 + win_h + 22], 16,
            fill=(0, 0, 0, 190))
    shadow = shadow.filter(ImageFilter.GaussianBlur(28))
    img.paste(Image.alpha_composite(
        Image.new("RGBA", (W, H), (0, 0, 0, 0)), shadow).convert("RGB"),
        (0, 0), shadow)

    win = Image.new("RGBA", (win_w, win_h), (0, 0, 0, 0))
    wd = ImageDraw.Draw(win)
    rounded(wd, [0, 0, win_w, win_h], 14, fill=WIN_BG, outline=BORDER, width=1)
    rounded(wd, [0, 0, win_w, 46], 14, fill=TITLE_BG)
    wd.rectangle([0, 24, win_w, 46], fill=TITLE_BG)
    for i in range(3):  # kaalZ terminal-frame style: dim dots, no colours
        cx = 24 + i * 26
        wd.ellipse([cx - 7, 16, cx + 7, 30], fill=BORDER)
    verb = cmd.split()[1] if cmd.startswith("flightzen ") else cmd.split()[0]
    title = f"flightzen · {verb}"
    tw = font(20).getlength(title)
    wd.text(((win_w - tw) / 2, 13), title, fill=DIM, font=font(20))
    try:  # wordmark bottom-right, like the official terminal-frame asset
        wm = Image.open(WORDMARK).convert("RGBA")
        wm_w = 130
        wm = wm.resize((wm_w, int(wm.height * wm_w / wm.width)),
                       Image.LANCZOS)
        wm.putalpha(wm.getchannel("A").point(lambda a: int(a * 0.7)))
        win.alpha_composite(wm, (win_w - wm.width - 26,
                                 win_h - wm.height - 20))
    except Exception:
        pass
    img.paste(win, (x0, y0), win)

    ty = y0 + 46 + pad_y
    for row in disp_rows:
        tx = x0 + pad_x
        for ch, color, bold in row:
            d.text((tx, ty), ch, fill=color, font=(fb if bold else f))
            tx += cw
        ty += lh

    path = f"{OUT_DIR}/{name}.png"
    img.save(path)
    img.crop((x0, y0, x0 + win_w, y0 + win_h)).save(
        f"{OUT_DIR}/{name}-win.png")
    print(f"{name}.png  {win_w}x{win_h} window, {len(disp_rows)} rows")


def main():
    diff_out = run(f"{BIN} diff fixtures/kz-sim-1.flightzen "
                   "fixtures/diff/kz-sim-1-moved-field.flightzen").split("\n")
    lint_out = run(f"{BIN} lint fixtures/kz-sim-1.flightzen").split("\n")
    explain_out = run(f"{BIN} explain --dict fixtures/kz-sim-1.flightzen "
                      "18c8c00000042f11010001").split("\n")
    decode_out = run(f"{BIN} decode --dict fixtures/kz-sim-1.flightzen "
                     "fixtures/packets/nominal.hex | head -2").split("\n")
    anom_cmd = (f"{BIN} decode --dict fixtures/kz-sim-1.flightzen "
                'fixtures/packets/faults.hex | grep -o \'"anomalies":[^]]*]\'')
    anom_out = run(anom_cmd).split("\n")

    render("cap-01-diff",
           "flightzen diff kz-sim-1.flightzen moved-field.flightzen",
           diff_out, sty_diff, font_size=25, cols=92)
    render("cap-02-diff-zoom",
           "flightzen diff kz-sim-1.flightzen moved-field.flightzen",
           [l for l in diff_out if l.startswith("BREAKING") or l.startswith("FAIL")],
           sty_diff, font_size=32, cols=78)
    render("cap-03-lint", "flightzen lint kz-sim-1.flightzen",
           lint_out, sty_lint, font_size=28, cols=95)
    render("cap-04-explain",
           "flightzen explain 18c8c00000042f11010001",
           explain_out, sty_explain, font_size=23, cols=100)
    render("cap-05-decode",
           "flightzen decode --dict kz-sim-1.flightzen nominal.hex",
           decode_out, sty_jsonl, font_size=17, cols=118, max_rows=32)
    render("cap-06-decode-anomalies",
           "flightzen decode --dict kz-sim-1.flightzen faults.hex "
           '| grep -o \'"anomalies":[^]]*]\'',
           anom_out, sty_jsonl, font_size=24, cols=92)
    gen_out = run(f"{BIN} gen fixtures/kz-sim-1.flightzen --target c "
                  "| head -32").split("\n")
    render("cap-07-gen-c",
           "flightzen gen kz-sim-1.flightzen --target c",
           gen_out, sty_c, font_size=19, cols=100)
    dict_out = run("head -26 fixtures/kz-sim-1.flightzen").split("\n")
    render("cap-08-dictionary",
           "cat kz-sim-1.flightzen",
           dict_out, sty_toml, font_size=21, cols=86)


if __name__ == "__main__":
    main()
