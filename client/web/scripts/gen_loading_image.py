"""Generates the animated loading screen image embedded in src/game/loading/loading-image.ts.

Usage (from client/web): python scripts/gen_loading_image.py <style> [--preview <dir>]
Requires Pillow (pip install pillow).

Styles:
  ribbons     abstract glowing ribbons and orbs
  cyberspace  Neuromancer-like matrix: dead-channel sky, misty natural forest, a round druid stone portal, perspective grid, data rain

Renders a cyclic animation in the chosen style and writes the zlib-compressed, base64 payload
(RGB bytes per pixel, each frame stored as a delta to the previous one) into the DATA_BASE64 constant of loading-image.ts.
"""

import argparse
import base64
import functools
import math
import random
import re
import zlib
from pathlib import Path

from PIL import Image

WIDTH, HEIGHT = 160, 90
FRAME_COUNT = 32

TARGET = Path(__file__).resolve().parent.parent / 'src' / 'game' / 'loading' / 'loading-image.ts'

RIBBONS = [
    # base y, amplitude, wavelength, phase, thickness, color, drift direction
    (34, 12, 95, 0.0, 3.2, (0.10, 0.85, 1.00), 1),
    (48, 14, 120, 1.7, 4.0, (0.95, 0.20, 0.85), -1),
    (60, 9, 80, 3.4, 2.6, (1.00, 0.72, 0.20), 1),
    (26, 8, 70, 4.6, 2.0, (0.45, 0.35, 1.00), -1),
]
ORBS = [
    # x, y, radius, color
    (118, 30, 9, (1.0, 0.85, 0.5)),
    (36, 58, 7, (0.3, 0.9, 1.0)),
    (82, 44, 5, (1.0, 0.4, 0.8)),
    (140, 66, 6, (0.6, 0.5, 1.0)),
]


Color = tuple[float, float, float]


def tone_map(r: float, g: float, b: float) -> tuple[int, int, int]:
    """Soft tone mapping keeps the glow cores bright without hard clipping."""
    return tuple(int(255 * (1 - math.exp(-v * 1.1)) ** 0.9) for v in (r, g, b))


def hash2(x: float, y: float) -> float:
    value = math.sin(x * 127.1 + y * 311.7) * 43758.5453
    return value - math.floor(value)


# Every renderer maps (x, y, u) to a color, where u in [0, 1) is the animation phase.
# u = 1 must match u = 0 so the loop is seamless: animate only with whole cycles of u.


def render_ribbons(x: int, y: int, u: float) -> tuple[int, int, int]:
    t = y / HEIGHT
    r, g, b = 0.012 + 0.02 * t, 0.02 + 0.03 * t, 0.07 + 0.07 * t
    for base_y, amp, wl, phase, thickness, color, direction in RIBBONS:
        p = phase + 2 * math.pi * u * direction
        cy = base_y + amp * math.sin(2 * math.pi * x / wl + p) + 4 * math.sin(2 * math.pi * x / (wl * 0.37) + p * 2)
        d = (y - cy) / thickness
        k = math.exp(-d * d) * 1.3 + 0.28 * math.exp(-(d * d) / 12)
        r, g, b = r + color[0] * k, g + color[1] * k, b + color[2] * k
    for i, (ox, oy, radius, color) in enumerate(ORBS):
        rad = radius * (1 + 0.18 * math.sin(2 * math.pi * u + i))
        d = ((x - ox) ** 2 + (y - oy) ** 2) / (rad * rad)
        k = 1.6 * math.exp(-d * 2.2) + 0.3 * math.exp(-d * 0.35)
        r, g, b = r + color[0] * k, g + color[1] * k, b + color[2] * k
    return tone_map(r, g, b)


HORIZON = 46
VANISH_X = 80
CYAN = (0.10, 0.90, 1.00)
MAGENTA = (1.00, 0.15, 0.70)
ICE_GREEN = (0.35, 1.00, 0.25)
# Druid portal: a round ring of carved stones standing on the horizon, with a glowing vortex inside.
PORTAL_X = VANISH_X
PORTAL_RX, PORTAL_RY = 10, 14  # outer radii of the stone ring
PORTAL_Y = HORIZON - PORTAL_RY + 1
PORTAL_RING = 0.76  # inner edge of the ring, relative to the outer radii
PORTAL_STONES = 11
MAGIC = (0.25, 0.75, 1.00)
FIREFLY = (1.00, 0.90, 0.45)
FIREFLIES = [(random.Random(i).uniform(-18, 18), random.Random(i + 50).random(), 1 + i % 2) for i in range(9)]


def portal_ring(x: int, y: int) -> tuple[float, float, int]:
    """Normalized radius, position along the current stone (0..1) and stone index of a pixel."""
    ex, ey = (x - PORTAL_X) / PORTAL_RX, (y - PORTAL_Y) / PORTAL_RY
    along = (math.atan2(ey, ex) / (2 * math.pi) + 0.25) % 1 * PORTAL_STONES
    return math.hypot(ex, ey), along % 1, int(along)


FOREST_LAYERS = [
    # tree count, base height, height variation, foliage color, bark color, haze (0 = none, 1 = sky color)
    (26, 10, 8, (0.20, 0.32, 0.27), (0.20, 0.24, 0.23), 0.35),
    (18, 16, 12, (0.15, 0.36, 0.17), (0.25, 0.18, 0.11), 0.12),
    (11, 26, 16, (0.11, 0.30, 0.12), (0.30, 0.18, 0.09), 0.0),
]


def make_trees(layer: int, count: int, base: float, variation: float) -> list[tuple]:
    rng = random.Random(1000 + layer)
    trees = []
    for i in range(count):
        x = (i + rng.uniform(-0.4, 0.4)) * WIDTH / count + rng.uniform(-3, 3)
        if layer > 0 and abs(x - PORTAL_X) < PORTAL_RX + 3 + layer * 3:
            continue
        height = base + rng.uniform(0, variation)
        conifer = rng.random() < 0.7
        trees.append((x, height, conifer, rng.uniform(0.32, 0.5), rng.uniform(0.32, 0.5), rng.random() * 100))
    return trees


TREES = [make_trees(i, count, base, var) for i, (count, base, var, *_) in enumerate(FOREST_LAYERS)]


def crown_half_width(tree: tuple, x: float, y: float) -> float:
    """Half width of the crown at row y on the side of x; ragged and asymmetric, negative outside the crown."""
    cx, height, conifer, slope_left, slope_right, seed = tree
    depth = y - (HORIZON - height)
    if depth < 0:
        return -1
    if conifer:
        # Branch tiers stick out irregularly; each side has its own slope and noise.
        slope = slope_left if x < cx else slope_right
        ragged = 0.55 + 0.9 * hash2(seed + (x < cx) * 31, math.floor(depth / 2))
        return depth * slope * ragged + (0.6 if depth < 2 else 0)
    # Broadleaf: lumpy round crown on a visible trunk.
    radius = height * 0.32
    cy = HORIZON - height + radius
    lump = 0.75 + 0.5 * hash2(seed + math.floor(math.atan2(y - cy, x - cx) * 2.5), 7)
    return math.sqrt(max(0.0, (radius * lump) ** 2 - (y - cy) ** 2))


def tree_hit(tree: tuple, x: float, y: float) -> str | None:
    cx, height, conifer, *_ = tree
    if y > HORIZON or y < HORIZON - height:
        return None
    dx = abs(x - cx)
    crown_bottom = HORIZON - (2 if conifer else height * 0.35)
    if y <= crown_bottom and dx <= crown_half_width(tree, x, y):
        return 'foliage'
    if dx <= (0.5 if conifer else 0.8) and y > HORIZON - height * 0.5:
        return 'bark'
    return None


@functools.cache
def forest_pixel(x: int, y: int) -> tuple[Color, float] | None:
    """Static forest color at (x, y) and its haze amount, or None where the sky shows through."""
    for layer in range(len(FOREST_LAYERS) - 1, -1, -1):
        _, _, _, foliage, bark, haze = FOREST_LAYERS[layer]
        for i, tree in enumerate(TREES[layer]):
            hit = tree_hit(tree, x, y)
            if hit is None:
                continue
            if hit == 'bark':
                return bark, haze
            # Needle texture plus a cool moonlit rim on the upper-left edge.
            k = 0.75 + 0.5 * hash2(x * 3.1 + i, y * 1.7 + layer)
            lit = tree_hit(tree, x - 1, y - 1) is None
            color = tuple(v * k + (0.18 * (1 - haze) if lit else 0) for v in foliage)
            return color, haze
    return None


RAIN_COLUMNS = [(x, 1 + int(hash2(x, 3.0) * 3), hash2(x, 9.0)) for x in range(3, WIDTH, 7)]


def add(c: list[float], color: Color, k: float) -> None:
    c[0] += color[0] * k
    c[1] += color[1] * k
    c[2] += color[2] * k


def render_cyberspace(x: int, y: int, u: float) -> tuple[int, int, int]:
    c = [0.0, 0.0, 0.0]

    if y < HORIZON:
        # "The color of television, tuned to a dead channel": murky gray-teal sky with faint static.
        t = y / HORIZON
        static = (hash2(x * 1.7, y * 2.3) - 0.5) * 0.05
        add(c, (0.05, 0.07, 0.09), 1 + t * 1.6 + static * 10)
    else:
        add(c, (0.0, 0.015, 0.03), 1)

    # Horizon glow.
    d = (y - HORIZON) / 2.5
    add(c, MAGENTA, 0.08 * math.exp(-d * d))
    add(c, CYAN, 0.10 * math.exp(-d * d / 6))

    # Perspective grid on the floor; rows stream toward the viewer, one row spacing per loop.
    if y > HORIZON:
        depth = 40 / (y - HORIZON + 0.5)
        row = (depth - u * 2) / 2
        row_line = math.exp(-((row - round(row)) ** 2) / (0.002 * depth * depth + 0.001))
        col = (x - VANISH_X) / (y - HORIZON + 0.5) * 2.2
        col_line = math.exp(-((col - round(col)) ** 2) / 0.006)
        # Fade lines out toward the horizon where they get denser than a pixel.
        fade = min(1.0, (y - HORIZON) / 30) ** 2
        add(c, CYAN, (row_line * 0.55 * min(1.0, (y - HORIZON) / 12) + col_line * 0.7) * fade)

    # Falling data streams in the sky.
    for column, speed, phase in RAIN_COLUMNS:
        if x == column and y < HORIZON - 2:
            head = (phase + u * speed) % 1 * (HORIZON + 20) - 10
            trail = head - y
            if 0 <= trail < 12 and hash2(x, y) > 0.3:
                add(c, ICE_GREEN, 0.55 * (1 - trail / 12) ** 2)

    # Forest in layers; distant trees fade into the sky color.
    forest = forest_pixel(x, y)
    if forest is not None:
        color, haze = forest
        c[:] = [v * (1 - haze) + s * haze for v, s in zip(color, c)]

    # Portal light spills onto the surrounding trees.
    if forest is not None:
        spill = math.exp(-math.hypot((x - PORTAL_X) / 1.6, y - PORTAL_Y) / 9)
        add(c, MAGIC, 0.4 * spill)

    # Low mist drifting through the forest floor, two waves across the width per loop.
    mist = math.exp(-(((y - HORIZON + 3) / 5) ** 2)) * (0.6 + 0.4 * math.sin(2 * math.pi * (2 * x / WIDTH - u)))
    add(c, (0.10, 0.16, 0.17), 0.8 * mist)

    # Druid portal: swirling vortex inside a ring of mossy stones with pulsing runes.
    r, along, stone = portal_ring(x, y)
    if r < PORTAL_RING:
        q = r / PORTAL_RING
        ex, ey = (x - PORTAL_X) / PORTAL_RX, (y - PORTAL_Y) / PORTAL_RY
        swirl = 0.5 + 0.5 * math.sin(3 * math.atan2(ey, ex) + 7 * q - 2 * math.pi * u * 2)
        inner = [v * 0.3 for v in c]
        add(inner, MAGIC, 0.25 + 0.55 * swirl * q)
        add(inner, (0.80, 0.95, 1.0), 1.0 * math.exp(-q * q * 5) * (0.85 + 0.15 * math.sin(2 * math.pi * u)))
        c[:] = inner
    elif r <= 1 + (hash2(stone, 2.2) - 0.5) * 0.08:
        joint = along < 0.07 or along > 0.93
        moss = hash2(math.floor(x / 2) + 5, math.floor(y / 2)) > 0.6 or (y < PORTAL_Y and r > 0.92 and hash2(x, 8) > 0.4)
        k = 0.8 + 0.4 * hash2(x * 1.3, y * 2.1)
        stone_color = (0.15, 0.27, 0.10) if moss else (0.27, 0.28, 0.26)
        c[:] = [v * k * (0.35 if joint else 1) for v in stone_color]
        # Vortex light on the inner rim.
        add(c, MAGIC, 0.4 * math.exp(-(r - PORTAL_RING) * 25))
        # One rune per stone, pulsing with its own phase.
        if 0.84 <= r <= 0.93 and 0.35 <= along <= 0.65:
            add(c, MAGIC, 0.5 + 0.9 * (0.5 + 0.5 * math.sin(2 * math.pi * (u + hash2(stone, 6.6)))))
    else:
        add(c, MAGIC, 0.35 * math.exp(-(r - 1) * 4))

    # Fireflies rising around the portal, each looping once or twice.
    for offset, phase, speed in FIREFLIES:
        t = (phase + u * speed) % 1
        fx = PORTAL_X + offset + 1.5 * math.sin(2 * math.pi * (t * 2 + phase))
        fy = HORIZON - 2 - t * 34
        d2 = (x - fx) ** 2 + (y - fy) ** 2
        add(c, FIREFLY, 1.1 * math.sin(math.pi * t) * math.exp(-d2 * 1.5))

    # Veil light reflected on the floor.
    if y > HORIZON:
        add(c, MAGIC, 0.5 * math.exp(-(((x - PORTAL_X) / 5) ** 2)) * math.exp(-(y - HORIZON) / 12))

    return tone_map(*c)


STYLES = {
    'ribbons': render_ribbons,
    'cyberspace': render_cyberspace,
}


def render_frames(render_pixel) -> Image.Image:
    """All frames stacked vertically."""
    image = Image.new('RGB', (WIDTH, HEIGHT * FRAME_COUNT))
    pixels = image.load()
    for frame in range(FRAME_COUNT):
        u = frame / FRAME_COUNT
        for y in range(HEIGHT):
            for x in range(WIDTH):
                pixels[x, frame * HEIGHT + y] = render_pixel(x, y, u)
    return image


def encode(image: Image.Image) -> str:
    """First frame as is, then each frame as the byte-wise difference (mod 256) to the previous one."""
    data = image.tobytes()
    frame_size = WIDTH * HEIGHT * 3
    delta = bytearray(data)
    for i in range(frame_size, len(data)):
        delta[i] = (data[i] - data[i - frame_size]) & 0xFF
    return base64.b64encode(zlib.compress(bytes(delta), 9)).decode()


def write_target(data: str) -> None:
    chunks = ',\n'.join(f"    '{data[i:i + 120]}'" for i in range(0, len(data), 120))
    source = TARGET.read_text(encoding='utf-8')
    replacements = [
        (r'const IMAGE_WIDTH = \d+;', f'const IMAGE_WIDTH = {WIDTH};'),
        (r'const IMAGE_HEIGHT = \d+;', f'const IMAGE_HEIGHT = {HEIGHT};'),
        (r'const FRAME_COUNT = \d+;', f'const FRAME_COUNT = {FRAME_COUNT};'),
        (r"const DATA_BASE64 = \[\n.*?\n\]\.join\(''\);", f"const DATA_BASE64 = [\n{chunks}\n].join('');"),
    ]
    for pattern, value in replacements:
        source, count = re.subn(pattern, lambda _: value, source, count=1, flags=re.S)
        if count != 1:
            raise SystemExit(f'pattern not found in {TARGET}: {pattern}')
    TARGET.write_text(source, encoding='utf-8')


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('style', choices=STYLES.keys())
    parser.add_argument('--preview', type=Path, help='directory to write a few upscaled preview frames into')
    args = parser.parse_args()

    image = render_frames(STYLES[args.style])
    write_target(encode(image))
    print(f'updated {TARGET}')

    if args.preview:
        args.preview.mkdir(parents=True, exist_ok=True)
        for frame in (0, FRAME_COUNT // 2):
            crop = image.crop((0, frame * HEIGHT, WIDTH, (frame + 1) * HEIGHT))
            crop.resize((WIDTH * 4, HEIGHT * 4), Image.NEAREST).save(args.preview / f'loading_{args.style}_{frame}.png')


if __name__ == '__main__':
    main()
