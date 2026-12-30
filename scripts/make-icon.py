"""Rebuild DuoLeaf's committed 32-bit icons with Pillow (design time only).

    python scripts/make-icon.py --preview target/duoleaf-icon.png
    python scripts/make-icon.py

The glyph uses a 100-unit drawing grid. Render each ICO size individually so
that the gutter stays open even on a 16px taskbar or file-association icon.
"""

from argparse import ArgumentParser
from pathlib import Path

from PIL import Image, ImageDraw, ImageOps

ROOT = Path(__file__).resolve().parents[1]
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)


def curve(start, *segments):
    """Flatten joined cubic Bezier segments into one closed silhouette."""
    points = [start]
    for a, b, end in segments:
        for i in range(1, 49):
            t = i / 48
            u = 1 - t
            points.append(tuple(
                u**3 * p + 3*u*u*t * q + 3*u*t*t * r + t**3 * s
                for p, q, r, s in zip(start, a, b, end)
            ))
        start = end
    return points


def icon(size):
    n = size * (12 if size < 48 else 5)
    gradient = Image.linear_gradient('L').rotate(45, expand=True, resample=Image.Resampling.BICUBIC)
    # Crop to the inscribed square: jade upper left, deep blue lower right.
    gradient = gradient.crop((92, 92, 272, 272)).resize((n, n), Image.Resampling.BICUBIC)
    bg = ImageOps.colorize(gradient, '#19BBA0', '#1744BB', mid='#087DC7',
                           blackpoint=9, whitepoint=235, midpoint=125)
    mask = Image.new('L', (n, n))
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, n - 1, n - 1), radius=0.235*n, fill=255)
    bg.putalpha(mask)
    draw = ImageDraw.Draw(bg)
    spine = 46.2 if size < 32 else 47.2
    leaf = curve((spine, 75),
                 ((37, 66), (27, 66), (17, 64)),
                 ((15.7, 63.7), (15, 63), (15, 61)),
                 ((15, 49), (15, 34), (15, 23)),
                 ((15, 21.6), (16, 21), (17, 21)),
                 ((35, 23), (spine, 31), (spine, 47)),
                 ((spine, 55), (spine, 64), (spine, 75)))
    # The lower page and turned leaf are separated by a rising ribbon of sky.
    vein = curve((spine + 1, 67),
                 ((39, 56), (29, 53), (24, 36)),
                 ((32, 49), (43, 50), (spine + 1, 58)),
                 ((spine + 1, 61), (spine + 1, 64), (spine + 1, 67)))
    pristine = bg.copy()
    for right in (False, True):
        def mapped(shape):
            return [(round((100-x if right else x) * n/100), round((y + 2) * n/100))
                    for x, y in shape]
        draw.polygon(mapped(leaf), fill='white')
        cut = Image.new('L', (n, n))
        ImageDraw.Draw(cut).polygon(mapped(vein), fill=255)
        bg.paste(pristine, mask=cut)
    return bg.resize((size, size), Image.Resampling.LANCZOS)


def generate(preview):
    images = {s: icon(s) for s in SIZES}
    if preview:
        board = Image.new('RGB', (672, 300), '#F2F5FA')
        ImageDraw.Draw(board).rectangle((300, 150, board.width, board.height), fill='#18243C')
        board.paste(images[256], (22, 22), images[256])
        for y in (75, 225):
            x = 322
            for s in (96, 64, 48, 32, 24, 16):
                board.paste(images[s], (x, y-s//2), images[s])
                x += s + 9
        board.save(preview)
        return
    assets = ROOT / 'assets'
    images[256].save(assets/'icon.ico', sizes=[(s, s) for s in SIZES],
                     append_images=[images[s] for s in SIZES[:-1]])
    (assets/'icon_32.rgba').write_bytes(images[32].tobytes())
    with Image.open(assets/'icon.ico') as ico:
        assert ico.ico.sizes() == {(s, s) for s in SIZES}
        for s in SIZES:
            assert ico.ico.getimage((s, s)).convert('RGBA').tobytes() == images[s].tobytes()


if __name__ == '__main__':
    parser = ArgumentParser(description=__doc__)
    parser.add_argument('--preview', type=Path, help='Only write the PNG proof sheet')
    generate(parser.parse_args().preview)
