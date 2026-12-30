"""Рисует значок программы: треугольник воспроизведения, рассечённый монтажной склейкой."""
import struct, subprocess, sys, os
FF = os.path.join(os.path.dirname(__file__), '..', 'third_party', 'ffmpeg', 'bin', 'ffmpeg.exe')
OUT = os.path.join(os.path.dirname(__file__), '..', 'crates', 'app', 'assets')
def pixel(x, y):
    # Координаты 0..1. Возвращает цвет и непрозрачность.
    r = 0.22
    dx, dy = max(r - x, x - (1 - r), 0), max(r - y, y - (1 - r), 0)
    if dx * dx + dy * dy > r * r: return (0, 0, 0, 0)
    bg = (44 - 24 * y, 44 - 24 * y, 44 - 24 * y, 255)
    cut = 0.505 + (0.5 - y) * 0.16
    a, b, h = 0.27, 0.79, 0.29
    k = (x - a) / (b - a)
    if 0 <= k <= 1 and abs(y - 0.5) <= h * (1 - k):
        if abs(x - cut) < 0.032: return bg
        return (76, 159, 255, 255) if x < cut else (240, 240, 240, 255)
    return bg
def draw(n):
    s, out = 4, bytearray()
    for y in range(n):
        for x in range(n):
            c = [pixel((x + (i + .5) / s) / n, (y + (j + .5) / s) / n) for i in range(s) for j in range(s)]
            a = sum(p[3] for p in c)
            out += bytes([round(sum(p[k] * p[3] for p in c) / a) if a else 0 for k in range(3)] + [round(a / len(c))])
    return bytes(out)
pngs = []
for n in (16, 24, 32, 48, 64, 256):
    raw = draw(n)
    if n == 64: open(os.path.join(OUT, 'icon64.rgba'), 'wb').write(raw)
    p = subprocess.run([FF, '-v', 'error', '-f', 'rawvideo', '-pix_fmt', 'rgba', '-s', f'{n}x{n}', '-i', '-', '-f', 'image2pipe', '-c:v', 'png', '-'], input=raw, capture_output=True)
    pngs.append((n, p.stdout))
o, off = struct.pack('<HHH', 0, 1, len(pngs)), 6 + 16 * len(pngs)
for n, p in pngs:
    o += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(p), off); off += len(p)
open(os.path.join(OUT, 'icon.ico'), 'wb').write(o + b''.join(p for _, p in pngs))
open(sys.argv[1], 'wb').write(pngs[-1][1]) if len(sys.argv) > 1 else None
