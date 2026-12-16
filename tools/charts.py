"""Create the synthetic, text-free color targets used for offline and live checks."""
from pathlib import Path
import struct
import sys
import zlib


def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))


def chart(path, palette, spot=False):
    # 3 x 2 large cells, neutral separators and a stepped grey ramp at the foot.
    w, h = 768, 512
    scanlines = bytearray()
    for y in range(h):
        scanlines.append(0)
        for x in range(w):
            if spot and (x-384)**2+(y-113)**2<=8**2:
                c=(10,10,10)
            elif y >= 448:
                c = (18 + 14 * (x // 48),) * 3
            elif 8 <= (x % 256) < 248 and 8 <= (y % 224) < 216:
                c = palette[3 * (y // 224) + x // 256]
            else:
                c = (55, 55, 55)
            scanlines.extend(c)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr)
                     + chunk(b"IDAT", zlib.compress(scanlines, 6)) + chunk(b"IEND", b""))


if __name__ == "__main__":
    root = Path(sys.argv[1])
    root.mkdir(parents=True, exist_ok=True)
    chart(root / "a.png", [(36, 46, 65), (64, 72, 100), (87, 100, 124),
                          (28, 35, 50), (52, 63, 85), (125, 135, 164)])
    chart(root / "b.png", [(91, 151, 174), (195, 99, 40), (163, 144, 184),
                          (104, 102, 88), (113, 165, 91), (40, 71, 213)])
    chart(root / "c.png", [(57, 159, 128), (198, 182, 87), (86, 114, 156),
                          (203, 47, 63), (143, 131, 118), (95, 161, 193)])
    chart(root / "d.png", [(57, 159, 128), (198, 182, 87), (86, 114, 156),
                          (203, 47, 63), (143, 131, 118), (95, 161, 193)], spot=True)
