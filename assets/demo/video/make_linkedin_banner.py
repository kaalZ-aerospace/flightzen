#!/usr/bin/env python3
"""LinkedIn showcase-page assets for FlightZen (1128x191 cover + avatar copy).

The page avatar overlaps the banner's left ~330px, so the layout keeps that
zone clean: mono copy sits center, FZ wordmark right. Same visual language as
the kaalZ linkedin cover: dark field + tick ruler.
"""
from PIL import Image, ImageDraw, ImageFont

W, H = 1128, 191
HQ = "/Users/ganesha/apps/kaalZ-space/assets/brand/png/flightzen"
FONT = "/Users/ganesha/Library/Fonts/JetBrainsMono-VariableFont_wght.ttf"
OUT = "/Users/ganesha/Downloads/demo-flightZen/social-assets"

BG = (10, 10, 12)
GREY = (150, 157, 166)
ORANGE = (255, 77, 26)
TICK = (52, 56, 64)

TEXT_X = 356          # clear of the avatar overlap zone (~330px)


def main():
    im = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(im)

    f_tag = ImageFont.truetype(FONT, 26)
    f_sub = ImageFont.truetype(FONT, 19)
    d.text((TEXT_X, 36), "spacecraft packet", font=f_tag, fill=GREY)
    d.text((TEXT_X, 72), "dictionaries as code", font=f_tag, fill=GREY)
    d.text((TEXT_X, 116), "calm before flight · Apache-2.0",
           font=f_sub, fill=ORANGE)

    logo = Image.open(f"{HQ}/flightzen-logo-dark@2x.png").convert("RGBA")
    lw = 250
    lg = logo.resize((lw, int(lw * logo.height / logo.width)), Image.LANCZOS)
    im.paste(lg, (W - lw - 56, (H - lg.height) // 2 - 14), lg)

    # tick ruler along the bottom (matches kaalZ linkedin banner)
    y0 = H - 22
    for i in range(0, W, 12):
        h = 14 if i % 60 == 0 else 7
        d.line([(i, y0 + (20 - h)), (i, y0 + 20)], fill=TICK, width=2)

    im.save(f"{OUT}/linkedin-showcase-banner.png")

    # avatar: official 500px monogram is already LinkedIn-compliant
    Image.open(f"{HQ}/flightzen-avatar-dark.png").save(
        f"{OUT}/linkedin-showcase-avatar.png")
    print("written:", OUT)


if __name__ == "__main__":
    main()
