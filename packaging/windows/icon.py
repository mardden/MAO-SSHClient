"""Draws mao-sshclient.ico and .png again, after a change to the drawing in ../macos/bundle.py:

    python3 packaging/windows/icon.py
"""

import pathlib
import struct
import sys
import zlib

HERE = pathlib.Path(__file__).parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "macos"))
from bundle import picture  # noqa: E402


def bitmap(size):
    """The small sizes as plain bitmaps, which every part of Windows reads."""
    png = picture(size)
    # `picture` writes one IDAT, right after the 33 bytes of the signature and the IHDR.
    length = struct.unpack(">I", png[33:37])[0]
    raw = zlib.decompress(png[41 : 41 + length])
    rows = [raw[j * (size * 4 + 1) + 1 : (j + 1) * (size * 4 + 1)] for j in range(size)]
    pixels = bytearray()
    for row in reversed(rows):
        for i in range(0, len(row), 4):
            r, g, b, a = row[i : i + 4]
            pixels += bytes((b, g, r, a))
    mask = bytes((size + 31) // 32 * 4 * size)
    return struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(pixels) + len(mask), 0, 0, 0, 0) + pixels + mask


images = [(n, bitmap(n)) for n in (16, 20, 24, 32, 40, 48, 64)] + [(256, picture(256))]
head, at = struct.pack("<HHH", 0, 1, len(images)), 6 + 16 * len(images)
for size, data in images:
    head += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), at)
    at += len(data)
(HERE / "mao-sshclient.ico").write_bytes(head + b"".join(data for _, data in images))
(HERE / "mao-sshclient.png").write_bytes(picture(256))
