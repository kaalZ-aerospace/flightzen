#!/usr/bin/env python3
"""Composite real kaalZ/FlightZen brand assets onto the generated frames.

Reads frames from ~/Downloads/demo-flightZen/frames/, writes branded
versions to assets/demo/video/branded/. Quads are given in view pixels
(1568-wide preview) and scaled to the 2752x1536 originals.

    python3 assets/demo/video/composite_brand.py
"""

import os
from PIL import Image, ImageDraw, ImageFilter

FRAMES = "/Users/ganesha/Downloads/demo-flightZen/frames"
OUT = "/Users/ganesha/apps/flightzen/assets/demo/video/branded"
CAP = "/Users/ganesha/apps/flightzen/assets/demo/video"
HQ = "/Users/ganesha/apps/kaalZ-space/assets/brand/png"

PATCH = f"{HQ}/print/mission-patch-dark.png"          # kaalZ mission patch
STICKER = f"{HQ}/flightzen/flightzen-sticker-launch-dark.png"
TRI_DARK = f"{HQ}/flightzen/flightzen-crate-logo-dark.png"   # white ink
TRI_LIGHT = f"{HQ}/flightzen/flightzen-crate-logo-light.png" # dark ink

SX = 2752 / 1568.0
SY = 1536 / 875.0


def _solve(A, B):
    """Gaussian elimination, n x n."""
    n = len(B)
    for i in range(n):
        p = max(range(i, n), key=lambda r: abs(A[r][i]))
        A[i], A[p] = A[p], A[i]
        B[i], B[p] = B[p], B[i]
        for r in range(i + 1, n):
            f = A[r][i] / A[i][i]
            A[r] = [a - f * b for a, b in zip(A[r], A[i])]
            B[r] -= f * B[i]
    for i in range(n - 1, -1, -1):
        B[i] = (B[i] - sum(A[i][j] * B[j] for j in range(i + 1, n))) / A[i][i]
    return B


def find_coeffs(target, source):
    """Perspective coeffs mapping target (output) -> source (input)."""
    matrix, B = [], []
    for (x1, y1), (x2, y2) in zip(target, source):
        matrix.append([x1, y1, 1, 0, 0, 0, -x2 * x1, -x2 * y1])
        matrix.append([0, 0, 0, x1, y1, 1, -y2 * x1, -y2 * y1])
        B += [x2, y2]
    return _solve(matrix, B)


def paste_warp(base, overlay_path, quad_view, opacity=0.95, blur=0.5,
               scale=1.0):
    """Warp overlay into quad [(tl),(tr),(br),(bl)] given in view px."""
    ov = Image.open(overlay_path).convert("RGBA")
    quad = [(x * SX * scale if False else x * SX, y * SY)
            for x, y in quad_view]
    coeffs = find_coeffs(quad, [(0, 0), (ov.width, 0),
                                (ov.width, ov.height), (0, ov.height)])
    warped = ov.transform(base.size, Image.PERSPECTIVE, coeffs,
                          Image.BICUBIC)
    if opacity < 1.0:
        a = warped.getchannel("A").point(lambda v: int(v * opacity))
        warped.putalpha(a)
    if blur:
        warped = warped.filter(ImageFilter.GaussianBlur(blur))
    base.alpha_composite(warped)


def load(n):
    return Image.open(f"{FRAMES}/{n}").convert("RGBA")


def save(img, name):
    img.convert("RGB").save(f"{OUT}/{name}", quality=95)
    print(f"{name} done")


def main():
    os.makedirs(OUT, exist_ok=True)

    # FRAME 3 — Maya at desk: dictionary on right monitor, trident on mug
    im = load("frame3.png")
    paste_warp(im, f"{CAP}/cap-08-dictionary-win.png",
               [(492, 132), (758, 118), (762, 478), (488, 468)],
               opacity=0.92, blur=0.6)
    paste_warp(im, TRI_LIGHT,
               [(360, 688), (422, 684), (424, 758), (360, 762)],
               opacity=0.9, blur=0.4)
    save(im, "frame3.png")

    # FRAME 4 — office: mission-patch poster, lid sticker, cubesat decal
    im = load("frame4.png")
    paste_warp(im, PATCH,
               [(28, 302), (98, 297), (101, 402), (29, 397)],
               opacity=0.95, blur=0.4)
    paste_warp(im, TRI_LIGHT,
               [(845, 378), (895, 382), (900, 425), (848, 422)],
               opacity=0.85, blur=0.3)
    paste_warp(im, PATCH,
               [(1040, 368), (1098, 365), (1102, 452), (1044, 456)],
               opacity=0.9, blur=0.4)
    save(im, "frame4.png")

    # FRAME 6 — 2AM: tiny trident on the mug (continuity prop)
    im = load("frame6.png")
    paste_warp(im, TRI_LIGHT,
               [(985, 575), (1035, 570), (1040, 645), (988, 650)],
               opacity=0.85, blur=0.4)
    save(im, "frame6.png")

    # FRAME 9 — relief: trident print on Maya's hoodie, mug logo
    im = load("FRAME9.png")
    paste_warp(im, TRI_DARK,
               [(995, 560), (1065, 555), (1070, 640), (990, 650)],
               opacity=0.8, blur=0.5)
    paste_warp(im, TRI_LIGHT,
               [(228, 700), (283, 695), (286, 758), (230, 763)],
               opacity=0.9, blur=0.4)
    save(im, "frame9.png")

    # FRAME 12 / 13 — screens are baked into the Higgsfield frames now;
    # raw frames pass through (no branded/*.png is produced).

    # FRAME 15 — first beacon: tiny trident on the main monitor bezel
    im = load("frame15.png")
    paste_warp(im, TRI_DARK,
               [(1205, 558), (1235, 558), (1236, 575), (1206, 575)],
               opacity=0.6, blur=0.3)
    save(im, "frame15.png")

    # FRAME 16 — calm room: trident on Priya's dark mug
    im = load("FRAME16.png")
    paste_warp(im, TRI_DARK,
               [(360, 445), (412, 440), (416, 508), (364, 512)],
               opacity=0.85, blur=0.4)
    save(im, "frame16.png")

    # FRAME 17 — orbit: trident decal on the flat gold panel
    im = load("FRAME17.png")
    paste_warp(im, TRI_LIGHT,
               [(575, 440), (665, 435), (672, 540), (582, 545)],
               opacity=0.75, blur=0.5)
    save(im, "frame17.png")


if __name__ == "__main__":
    main()
