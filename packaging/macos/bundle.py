"""Puts the Mac application together, and packs it once signed.

    bundle.py app <program> <version> <MAO-SSHClient.app>    the application folder, with its icon
    bundle.py zip <MAO-SSHClient.app> <file.zip>             the file to take to the Mac
"""

import math
import pathlib
import shutil
import struct
import sys
import zipfile
import zlib

HERE = pathlib.Path(__file__).parent


def segment(px, py, ax, ay, bx, by):
    """Distance from a point to a line."""
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)


def picture(size):
    """The same drawing as packaging/linux/mao-sshclient.svg, on its 128 x 128 grid."""
    unit = 128 / size
    rows = bytearray()
    for j in range(size):
        rows.append(0)
        y = (j + 0.5) * unit
        for i in range(size):
            x = (i + 0.5) * unit

            def cover(distance):
                return max(0.0, min(1.0, 0.5 - distance / unit))

            qx, qy = abs(x - 64) - 40, abs(y - 64) - 32
            box = math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - 16
            alpha = cover(box)
            color = (0x2B, 0x2B, 0x2E)
            arrow = min(segment(x, y, 30, 58, 48, 74), segment(x, y, 48, 74, 30, 90)) - 4.5
            line = segment(x, y, 60, 92, 94, 92) - 4.5
            for part, paint in ((y - 40, (0xD9, 0x68, 0x3A)), (arrow, (0xF2, 0xF2, 0xF2)), (line, (0x2F, 0xBF, 0x71))):
                c = cover(part)
                color = tuple(a + (b - a) * c for a, b in zip(color, paint))
            rows.extend((*(round(c) for c in color), round(alpha * 255)))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")


def icon():
    sizes = {n: picture(n) for n in (32, 64, 128, 256, 512)}
    kinds = ((b"ic11", 32), (b"ic12", 64), (b"ic07", 128), (b"ic13", 256), (b"ic08", 256), (b"ic14", 512), (b"ic09", 512))
    body = b"".join(kind + struct.pack(">I", len(sizes[n]) + 8) + sizes[n] for kind, n in kinds)
    return b"icns" + struct.pack(">I", len(body) + 8) + body


def app(program, version, out):
    contents = pathlib.Path(out) / "Contents"
    (contents / "MacOS").mkdir(parents=True, exist_ok=True)
    (contents / "Resources").mkdir(exist_ok=True)
    shutil.copyfile(program, contents / "MacOS/mao-sshclient")
    (contents / "MacOS/mao-sshclient").chmod(0o755)
    (contents / "Info.plist").write_text((HERE / "Info.plist").read_text("utf8").replace("@VERSION@", version), "utf8")
    (contents / "Resources/mao-sshclient.icns").write_bytes(icon())
    # The program's license and those of the libraries in it travel with every copy.
    for name in ("LICENSE", "THIRD-PARTY-LICENSES.txt"):
        shutil.copyfile(HERE.parent.parent / name, contents / "Resources" / name)


def pack(folder, out):
    folder = pathlib.Path(folder)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for path in sorted(p for p in folder.rglob("*") if p.is_file()):
            item = zipfile.ZipInfo.from_file(path, path.relative_to(folder.parent))
            item.create_system = 3
            # A Mac only starts what is marked as a program.
            item.external_attr = (0o100755 if path.parent.name == "MacOS" else 0o100644) << 16
            item.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(item, path.read_bytes())


if __name__ == "__main__":
    {"app": app, "zip": pack}[sys.argv[1]](*sys.argv[2:])
