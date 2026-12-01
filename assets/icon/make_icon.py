"""Draws the Zirkshot icon and writes zirkshot.svg, zirkshot-small.svg and
zirkshot.ico next to this script. Needs Pillow (`pip install pillow`).

The icon follows the Zirkumflex brand (https://zirkumflex-group.github.io/brand/):
a deep indigo object with the pale caret printed on it, no tile behind it.
The object is a viewfinder: corner brackets printed around the caret, as on
a camera screen. The smallest sizes use a drawing on a 16-pixel grid, so the
brackets land on whole pixels instead of blurring.

Shapes are in a 64-unit square. Every size is drawn from the shapes with
supersampling and box-filtered down, never scaled from another bitmap.
"""

import struct
import sys
from io import BytesIO
from pathlib import Path

from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent

# Brand colours: the badge indigo, the ribbon's pale front and back.
INDIGO = [(0.0, '#4f4fc4'), (0.55, '#2a2585'), (1.0, '#16124a')]
# Without the deepest stop, so the object still shows on a dark taskbar.
LIGHT_INDIGO = [(0.0, '#5353c8'), (1.0, '#2a2585')]
FRONT = [(0.0, '#c3cdff'), (1.0, '#ffffff')]
BACK = '#9fb2ff'

# The caret in its own 24-unit grid: the front (left) and back (right) leg.
CARET_FRONT = [(1.00, 20.64), (6.54, 20.64), (14.94, 3.36), (9.39, 3.36)]
CARET_BACK = [(9.88, 3.36), (14.94, 3.36), (23.00, 16.32), (17.95, 16.32)]

SMALL_SIZES = [16, 20]
LARGE_SIZES = [24, 32, 40, 48, 64, 256]


def gradient(stops):
    return ('linear', (0.2 * 64, 0.0), (0.8 * 64, 64.0), stops)


def rect(x, y, w, h, r, fill):
    return ('rect', x, y, w, h, r, fill)


def caret(cx, cy, width):
    """The caret's legs, `width` units wide, centred on (cx, cy)."""
    k = width / 22.0

    def place(points):
        return [(cx + (x - 12) * k, cy + (y - 12) * k) for x, y in points]

    front, back = place(CARET_FRONT), place(CARET_BACK)
    xs = [x for x, _ in front + back]
    ys = [y for _, y in front + back]
    # The front leg is pale at the bottom left and white at the top right.
    shine = ('linear', (min(xs), max(ys)), (max(xs), min(ys)), FRONT)
    return [('polygon', back, BACK), ('polygon', front, shine)]


def brackets(x, y, size, arm, thickness, radius, fill):
    """L-shaped marks in the corners of a square, each arm `arm` long."""
    shapes = []
    far = x + size
    for left, top, right, bottom in [(True, True, False, False), (False, True, True, False),
                                     (True, False, False, True), (False, False, True, True)]:
        ax = x if left else far - arm
        ay = y if top else far - thickness
        shapes.append(rect(ax, ay, arm, thickness, radius, fill))
        bx = x if left else far - thickness
        by = y if top else far - arm
        shapes.append(rect(bx, by, thickness, arm, radius, fill))
    return shapes


def large():
    return ([rect(6, 6, 52, 52, 11, gradient(INDIGO))]
            + brackets(12.5, 12.5, 39, 11, 4.5, 2.25, BACK)
            + caret(32, 32.8, 25))


def small():
    """On a 16-pixel grid: 4 units are one pixel at 16 px, and the brackets
    are one pixel wide on whole pixels."""
    return ([rect(4, 4, 56, 56, 10, gradient(LIGHT_INDIGO))]
            + brackets(12, 12, 40, 12, 4, 1, BACK)
            + caret(32, 32.6, 26))


# ---------------------------------------------------------------- rendering

def rgb(colour):
    colour = colour.lstrip('#')
    return tuple(int(colour[i:i + 2], 16) for i in (0, 2, 4))


def along(stops, t):
    t = min(max(t, 0.0), 1.0)
    for (t0, c0), (t1, c1) in zip(stops, stops[1:]):
        if t <= t1:
            f = 0.0 if t1 == t0 else (t - t0) / (t1 - t0)
            a, b = rgb(c0), rgb(c1)
            return tuple(round(a[i] + (b[i] - a[i]) * f) for i in range(3))
    return rgb(stops[-1][1])


def paint(fill, size, scale):
    if isinstance(fill, str):
        return Image.new('RGBA', (size, size), rgb(fill) + (255,))
    _, (x0, y0), (x1, y1), stops = fill
    dx, dy = x1 - x0, y1 - y0
    length2 = dx * dx + dy * dy
    # A linear gradient loses nothing when drawn small and stretched.
    base = min(size, 256)
    image = Image.new('RGBA', (base, base))
    pixels = image.load()
    for y in range(base):
        uy = (y + 0.5) * 64 / base
        for x in range(base):
            ux = (x + 0.5) * 64 / base
            pixels[x, y] = along(stops, ((ux - x0) * dx + (uy - y0) * dy) / length2) + (255,)
    return image.resize((size, size), Image.BILINEAR) if base < size else image


def coverage(shape, size, scale):
    mask = Image.new('L', (size, size), 0)
    draw = ImageDraw.Draw(mask)
    if shape[0] == 'rect':
        _, x, y, w, h, r, _ = shape
        box = [x * scale, y * scale, (x + w) * scale - 1, (y + h) * scale - 1]
        draw.rounded_rectangle(box, radius=r * scale, fill=255)
    else:
        draw.polygon([(x * scale, y * scale) for x, y in shape[1]], fill=255)
    return mask


def render(shapes, pixels):
    # 16 x 16 samples per pixel for the small sizes, 4 x 4 for the big ones.
    supersample = 16 if pixels <= 64 else 4
    size = pixels * supersample
    scale = size / 64.0
    image = Image.new('RGBA', (size, size), (0, 0, 0, 0))
    paints = {}
    for shape in shapes:
        fill = shape[-1]
        if repr(fill) not in paints:
            paints[repr(fill)] = paint(fill, size, scale)
        layer = Image.new('RGBA', (size, size), (0, 0, 0, 0))
        layer.paste(paints[repr(fill)], (0, 0), coverage(shape, size, scale))
        image = Image.alpha_composite(image, layer)
    return image.reduce(supersample)


# ---------------------------------------------------------------------- svg

def svg(shapes):
    defs, body, ids = [], [], {}

    def fill_of(fill):
        if isinstance(fill, str):
            return fill
        if repr(fill) not in ids:
            ids[repr(fill)] = f'g{len(ids)}'
            _, (x0, y0), (x1, y1), stops = fill
            stop_tags = ''.join(f'<stop offset="{o:g}" stop-color="{c}"/>' for o, c in stops)
            defs.append(f'<linearGradient id="{ids[repr(fill)]}" gradientUnits="userSpaceOnUse" '
                        f'x1="{x0:g}" y1="{y0:g}" x2="{x1:.2f}" y2="{y1:.2f}">{stop_tags}</linearGradient>')
        return f'url(#{ids[repr(fill)]})'

    for shape in shapes:
        if shape[0] == 'rect':
            _, x, y, w, h, r, fill = shape
            body.append(f'<rect x="{x:g}" y="{y:g}" width="{w:.2f}" height="{h:.2f}" '
                        f'rx="{r:g}" fill="{fill_of(fill)}"/>')
        else:
            points = ' '.join(f'{x:.2f},{y:.2f}' for x, y in shape[1])
            body.append(f'<polygon points="{points}" fill="{fill_of(shape[2])}"/>')
    lines = ['<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">',
             '<defs>' + ''.join(defs) + '</defs>'] + body + ['</svg>']
    return '\n'.join(lines) + '\n'


# ---------------------------------------------------------------------- ico

def bmp_entry(image):
    """A 32-bit icon bitmap: header, colour rows bottom-up, then the mask."""
    w, h = image.size
    header = struct.pack('<IiiHHIIiiII', 40, w, 2 * h, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = image.load()
    colour = bytearray()
    mask = bytearray()
    mask_stride = (w + 31) // 32 * 4
    for y in reversed(range(h)):
        row = bytearray(mask_stride)
        for x in range(w):
            r, g, b, a = pixels[x, y]
            colour += bytes((b, g, r, a))
            if a == 0:
                row[x // 8] |= 0x80 >> (x % 8)
        mask += row
    return header + bytes(colour) + bytes(mask)


def ico(images):
    """Icon file with BMP entries, and PNG for 256 px."""
    entries, data = [], []
    for image in images:
        if image.size[0] >= 256:
            buffer = BytesIO()
            image.save(buffer, 'PNG', optimize=True)
            data.append(buffer.getvalue())
        else:
            data.append(bmp_entry(image))
    offset = 6 + 16 * len(images)
    out = bytearray(struct.pack('<HHH', 0, 1, len(images)))
    for image, blob in zip(images, data):
        w, h = image.size
        out += struct.pack('<BBBBHHII', w % 256, h % 256, 0, 0, 1, 32, len(blob), offset)
        offset += len(blob)
    for blob in data:
        out += blob
    return bytes(out)


def main():
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE
    (out / 'zirkshot.svg').write_text(svg(large()), encoding='utf-8')
    (out / 'zirkshot-small.svg').write_text(svg(small()), encoding='utf-8')
    images = ([render(small(), s) for s in SMALL_SIZES]
              + [render(large(), s) for s in LARGE_SIZES])
    (out / 'zirkshot.ico').write_bytes(ico(images))
    print('wrote', out)


if __name__ == '__main__':
    main()
