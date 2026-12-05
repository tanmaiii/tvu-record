"""Generate the TVU Record icon using only Python's standard library."""
from pathlib import Path
import math
import struct
import zlib

ROOT = Path(__file__).resolve().parent.parent / "assets"
ROOT.mkdir(exist_ok=True)


def png(size):
    pixels = bytearray()
    for y in range(size):
        pixels.append(0)  # PNG filter: none
        for x in range(size):
            rgba = [0, 0, 0, 0]
            for sy in range(4):
                for sx in range(4):
                    px = (x + (sx + 0.5) / 4) * 128 / size
                    py = (y + (sy + 0.5) / 4) * 128 / size
                    dx, dy = max(abs(px - 64) - 40, 0), max(abs(py - 64) - 40, 0)
                    if math.hypot(dx, dy) > 18:
                        continue
                    radius = math.hypot(px - 64, py - 64)
                    color = (238, 55, 67) if radius <= 27 else (248, 250, 252) if 35 <= radius <= 41 else (28, 31, 39)
                    for channel in range(3):
                        rgba[channel] += color[channel]
                    rgba[3] += 255
            # Average premultiplied color, then restore straight alpha for PNG.
            covered = rgba[3] // 255
            pixels.extend([round(c / covered) if covered else 0 for c in rgba[:3]])
            pixels.append(round(rgba[3] / 16))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b"")


sizes = [16, 24, 32, 48, 64, 128, 256]
images = [png(size) for size in sizes]
(ROOT / "record.png").write_bytes(images[-1])
offset = 6 + 16 * len(sizes)
entries = bytearray()
for size, data in zip(sizes, images):
    entries.extend(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset))
    offset += len(data)
(ROOT / "record.ico").write_bytes(struct.pack("<HHH", 0, 1, len(sizes)) + entries + b"".join(images))
