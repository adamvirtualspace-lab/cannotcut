"""Draws cannotcut's icon: a green play triangle, cut through by a pair of scissors.

Writes, beside this file:
  cannotcut.ico      every size Windows asks for (16 to 256), for the exe and the installer
  icon-256.png       for the README and anywhere else a picture is wanted
  window-icon.rgba   64 by 64 raw RGBA, for the window's own icon (taskbar, Alt+Tab)
  wizard-small.bmp   the installer's corner picture
  wizard-large.bmp   the installer's picture down the side of its first and last pages

Run it again after changing the drawing: python crates/cannotcut-app/assets/make_icon.py
Needs Pillow.
"""
import math
import os

from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
# Drawn this big, then made smaller, so edges come out smooth.
BIG = 1024
ACCENT = (0x1F, 0xC8, 0x8C, 255)
ACCENT_DARK = (0x12, 0x8F, 0x63, 255)
BACK_TOP = (0x2D, 0x2E, 0x37, 255)
BACK_BOTTOM = (0x16, 0x17, 0x1C, 255)
WHITE = (0xF4, 0xF4, 0xF6, 255)


def rounded_square(size, radius):
    """The dark tile the icon sits on, lighter at the top."""
    tile = Image.new('RGBA', (size, size), (0, 0, 0, 0))
    shade = Image.new('RGBA', (size, size))
    pixels = shade.load()
    for y in range(size):
        t = y / (size - 1)
        color = tuple(round(a + (b - a) * t) for a, b in zip(BACK_TOP, BACK_BOTTOM))
        for x in range(size):
            pixels[x, y] = color
    mask = Image.new('L', (size, size), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, size - 1, size - 1), radius, fill=255)
    tile.paste(shade, (0, 0), mask)
    return tile


def triangle(draw, centre, size, color, corner):
    """A play triangle pointing right, its corners rounded by `corner`."""
    cx, cy = centre
    points = [
        (cx - size * 0.42, cy - size * 0.5),
        (cx - size * 0.42, cy + size * 0.5),
        (cx + size * 0.5, cy),
    ]
    # Rounded by drawing it thick: the polygon shrunk, with a line of width 2*corner round it.
    mx, my = sum(p[0] for p in points) / 3, sum(p[1] for p in points) / 3
    inner = []
    for px, py in points:
        dx, dy = px - mx, py - my
        length = math.hypot(dx, dy)
        shrink = corner * 2.0
        inner.append((px - dx / length * shrink, py - dy / length * shrink))
    draw.polygon(inner, fill=color)
    draw.line(inner + [inner[0]], fill=color, width=int(corner * 2), joint='curve')
    for px, py in inner:
        draw.ellipse((px - corner, py - corner, px + corner, py + corner), fill=color)


def scissors(layer, centre, size, angle, color, outline, outline_width):
    """Open scissors: two blades crossing at a pivot, a ring on each handle."""
    draw_size = int(size * 2)
    sheet = Image.new('RGBA', (draw_size, draw_size), (0, 0, 0, 0))
    d = ImageDraw.Draw(sheet)
    c = draw_size / 2
    s = size

    def parts(fill, grow):
        # Blades: long thin wedges from the pivot to the tips, opened a little.
        for side in (-1, 1):
            spread = math.radians(13) * side
            tip = (c + math.cos(spread) * s * 0.9, c + math.sin(spread) * s * 0.9)
            back = (c - math.cos(spread) * s * 0.12, c - math.sin(spread) * s * 0.12)
            normal = (-math.sin(spread), math.cos(spread))
            width = s * 0.115 + grow
            d.polygon([
                (back[0] + normal[0] * width, back[1] + normal[1] * width),
                (tip[0] + normal[0] * grow * 0.6, tip[1] + normal[1] * grow * 0.6),
                (tip[0] - normal[0] * grow * 0.6, tip[1] - normal[1] * grow * 0.6),
                (back[0] - normal[0] * width, back[1] - normal[1] * width),
            ], fill=fill)
            d.ellipse((tip[0] - grow, tip[1] - grow, tip[0] + grow, tip[1] + grow), fill=fill)
        # Handles: rings behind the pivot, on the other side from each blade.
        for side in (-1, 1):
            spread = math.radians(32) * side
            ring = (c - math.cos(spread) * s * 0.42, c - math.sin(spread) * s * 0.42)
            r = s * 0.22 + grow
            d.ellipse((ring[0] - r, ring[1] - r, ring[0] + r, ring[1] + r), fill=fill)
            # The arm from the ring to the pivot.
            d.line([ring, (c, c)], fill=fill, width=int(s * 0.15 + grow * 2))

    parts(outline, outline_width)
    parts(color, 0)
    # The holes in the rings, and the pivot.
    for side in (-1, 1):
        spread = math.radians(32) * side
        ring = (c - math.cos(spread) * s * 0.42, c - math.sin(spread) * s * 0.42)
        r = s * 0.105
        d.ellipse((ring[0] - r, ring[1] - r, ring[0] + r, ring[1] + r), fill=(0, 0, 0, 0))
    p = s * 0.05
    d.ellipse((c - p, c - p, c + p, c + p), fill=outline)
    sheet = sheet.rotate(-angle, resample=Image.BICUBIC, center=(c, c))
    layer.alpha_composite(sheet, (int(centre[0] - c), int(centre[1] - c)))


def draw(with_scissors=True):
    tile = rounded_square(BIG, BIG * 0.22)
    layer = Image.new('RGBA', (BIG, BIG), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    centre = (BIG * 0.53, BIG * 0.5)
    triangle(d, (centre[0] + BIG * 0.012, centre[1] + BIG * 0.02), BIG * 0.6, ACCENT_DARK, BIG * 0.05)
    triangle(d, centre, BIG * 0.6, ACCENT, BIG * 0.05)
    # The cut: a gap across the triangle where the scissors have gone through.
    gap = Image.new('L', (BIG, BIG), 0)
    gd = ImageDraw.Draw(gap)
    start = (BIG * 0.2, BIG * 0.2)
    end = (BIG * 0.86, BIG * 0.86) if with_scissors else (BIG * 0.9, BIG * 0.9)
    gd.line([start, end], fill=255, width=int(BIG * (0.035 if with_scissors else 0.06)))
    cleared = Image.new('RGBA', (BIG, BIG), (0, 0, 0, 0))
    layer = Image.composite(cleared, layer, gap)
    if with_scissors:
        scissors(layer, (BIG * 0.73, BIG * 0.73), BIG * 0.29, 45 + 180, WHITE, BACK_BOTTOM, BIG * 0.022)
    tile.alpha_composite(layer)
    return tile


def main():
    full = draw(True)
    plain = draw(False)
    sizes = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]
    # Below 40 pixels the scissors turn to noise: those sizes show the cut triangle alone.
    frames = [(plain if size < 40 else full).resize((size, size), Image.LANCZOS) for size in sizes]
    frames[-1].save(os.path.join(HERE, 'cannotcut.ico'), sizes=[(s, s) for s in sizes], append_images=frames[:-1])
    full.resize((256, 256), Image.LANCZOS).save(os.path.join(HERE, 'icon-256.png'))
    window = full.resize((64, 64), Image.LANCZOS)
    open(os.path.join(HERE, 'window-icon.rgba'), 'wb').write(window.tobytes())
    # Inno Setup's small wizard picture: 55 by 55 at 100%, more for larger screens; no alpha.
    small = Image.new('RGB', (110, 110), (255, 255, 255))
    small.paste(full.resize((110, 110), Image.LANCZOS), (0, 0), full.resize((110, 110), Image.LANCZOS))
    small.save(os.path.join(HERE, 'wizard-small.bmp'))
    # Inno Setup's large wizard picture: 164 by 314 at 100%; drawn at twice that.
    large = Image.new('RGBA', (328, 628))
    pixels = large.load()
    for y in range(628):
        t = y / 627
        color = tuple(round(a + (b - a) * t) for a, b in zip(BACK_TOP, BACK_BOTTOM))
        for x in range(328):
            pixels[x, y] = color
    emblem = full.resize((200, 200), Image.LANCZOS)
    large.alpha_composite(emblem, (64, 150))
    large.convert('RGB').save(os.path.join(HERE, 'wizard-large.bmp'))
    # A sheet of every size, to look at.
    sheet = Image.new('RGBA', (sum(sizes) + 10 * len(sizes) + 10, 276), (240, 240, 240, 255))
    x = 10
    for size, frame in zip(sizes, frames):
        sheet.alpha_composite(frame, (x, 10))
        x += size + 10
    sheet.save(os.path.join(HERE, '..', '..', '..', 'target', 'icon-sheet.png'))


main()
