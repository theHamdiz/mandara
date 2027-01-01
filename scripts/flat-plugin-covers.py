#!/usr/bin/env python3
"""Redraws the flat plugin covers (assets/plugins/*/cover.png and the embedded
cover.jpg). Run from the repository root. Needs Pillow, rsvg-convert and the
Inter font. Keep it in step with compose() in xtask/src/art.rs."""
import json, os, re, io, subprocess, sys
from multiprocessing import Pool
from PIL import Image, ImageDraw, ImageFont, ImageStat

BASE = (14, 22, 32)
FONT = '/usr/share/fonts/inter/Inter.ttc'

def one(r):
    src = f"assets/plugins/{r['id']}"
    svg = open(f'{src}/icon.svg').read()
    fill = re.search(r'<rect[^>]*?fill="#([0-9A-Fa-f]{6})"', svg)
    rgb = tuple(int(fill.group(1)[i:i+2], 16) for i in (0, 2, 4)) if fill else (28, 83, 122)
    bg = tuple(round(b * 0.62 + c * 0.38) for b, c in zip(BASE, rgb))
    canvas = Image.new('RGB', (1600, 900), bg)
    def icon(size, center):
        png = subprocess.run(['rsvg-convert', '-w', str(size), '-h', str(size), f'{src}/icon.svg'],
                             capture_output=True, check=True).stdout
        im = Image.open(io.BytesIO(png)).convert('RGBA')
        canvas.paste(im, (center[0] - size // 2, center[1] - size // 2), im)
    panel = r.get('panel')
    words, lines = r['name'].split(), []
    size = 72 if panel else 82
    font = ImageFont.truetype(FONT, size, index=0)
    try: font.set_variation_by_name('SemiBold')
    except Exception: pass
    limit = 690 if panel else 740
    for w in words:
        if lines and font.getlength(f'{lines[-1]} {w}') <= limit: lines[-1] += f' {w}'
        else: lines.append(w)
    if panel:
        icon(264, (259, 475 if len(lines) == 2 else 442))
        shot = Image.open(panel).convert('RGBA')
        if r.get('crop'):
            x, y, w, h = r['crop']
            shot = shot.crop((x, y, w, h))
        k = min(720 / shot.width, 770 / shot.height)
        shot = shot.resize((round(shot.width * k), round(shot.height * k)), Image.LANCZOS)
        mask = Image.new('L', shot.size, 0)
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, shot.width - 1, shot.height - 1), 24, fill=255)
        canvas.paste(shot, (1150 - shot.width // 2, 450 - shot.height // 2), mask)
    else:
        icon(500, (1130, 450))
    d = ImageDraw.Draw(canvas)
    for i, line in enumerate(lines):
        d.text((112, 112 + i * (size + 9)), line, font=font, fill=(255, 242, 213))
    canvas.quantize(256, dither=Image.Dither.NONE).save(f'{src}/cover.png', optimize=True)
    out = f"crates/mandara-ui/assets/plugin-art/{r['id']}"
    saved = Image.open(f'{src}/cover.png').convert('RGB')
    if os.path.isdir(out): saved.resize((960, 540), Image.LANCZOS).save(f'{out}/cover.jpg', quality=88, optimize=True)
    return r['id'], max(ImageStat.Stat(saved).stddev)

if __name__ == '__main__':
    records = json.load(open('assets/catalog.json'))
    with Pool(6) as pool:
        done = pool.map(one, records)
    print(len(done), 'covers; below the flatness check:', [i for i, s in done if s < 20])
