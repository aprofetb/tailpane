"""Draws the Tailpane icon: a blue tile with a three-pane grid of log lines.

Writes crates/tailpane/assets/tailpane.ico (16-256 px) and tailpane.png (256 px).
Run: python scripts/make_icon.py   (needs Pillow)
"""
from pathlib import Path

from PIL import Image, ImageDraw

S = 1024  # drawn large, then downscaled for clean edges
OUT = Path(__file__).resolve().parent.parent / "crates" / "tailpane" / "assets"


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(len(a)))


def draw() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # Tile with a vertical gradient.
    top, bottom = (40, 132, 255), (10, 72, 190)
    grad = Image.new("RGBA", (S, S))
    gd = ImageDraw.Draw(grad)
    for y in range(S):
        gd.line([(0, y), (S, y)], fill=lerp(top, bottom, y / (S - 1)) + (255,))
    mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=200, fill=255)
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)
    pane = (247, 250, 255, 255)
    # Three panes: one tall on the left, two stacked on the right.
    m, g = 150, 44  # outer margin, gap
    left = [m, m, S // 2 - g // 2, S - m]
    rt = [S // 2 + g // 2, m, S - m, S // 2 - g // 2]
    rb = [S // 2 + g // 2, S // 2 + g // 2, S - m, S - m]
    for r in (left, rt, rb):
        d.rounded_rectangle(r, radius=48, fill=pane)

    line = (120, 150, 200, 255)
    err = (232, 72, 72, 255)
    warn = (240, 170, 30, 255)

    def lines(r, widths, colors, h=34, step=78):
        x0, y0 = r[0] + 52, r[1] + 70
        for i, (w, c) in enumerate(zip(widths, colors)):
            y = y0 + i * step
            if y + h > r[3] - 40:
                break
            x1 = x0 + int((r[2] - r[0] - 104) * w)
            d.rounded_rectangle([x0, y, x1, y + h], radius=h // 2, fill=c)

    lines(left, [0.9, 0.7, 0.95, 0.6, 0.85, 0.75, 0.5, 0.9], [line, line, err, line, line, warn, line, line])
    lines(rt, [0.85, 0.6, 0.9], [line, line, line])
    lines(rb, [0.7, 0.9, 0.55], [line, err, line])
    return img


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    big = draw()
    big.resize((256, 256), Image.LANCZOS).save(OUT / "tailpane.png")
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    big.resize((256, 256), Image.LANCZOS).save(OUT / "tailpane.ico", sizes=[(s, s) for s in sizes])
    print("wrote", OUT / "tailpane.ico", "and", OUT / "tailpane.png")


if __name__ == "__main__":
    main()
