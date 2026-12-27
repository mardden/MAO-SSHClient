#!/usr/bin/env python3
"""Makes the README's video, docs/img/demo-<language>.webp.

    cargo build --features devtools
    python3 tools/demo_video.py [pt-BR|en-US] [folder for the result]

Plays src/video.rs (practice servers only, nothing of the person's), then adds to each picture the
pointer and the caption, and joins them. Needs Pillow with WebP (pip install pillow).
Afterwards run `cargo build` again, so the program is left without --demo.
"""
import json
import os
import subprocess
import sys
import tempfile
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont, features

ROOT = Path(__file__).resolve().parent.parent
# The same as in src/video.rs.
FPS = 15
SECONDS = 72
BAR = 46
ACCENT = (214, 104, 56)
FONTS = ["/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", "DejaVuSans-Bold.ttf", "arialbd.ttf", "Arial Bold.ttf"]
# The pointer's outline, at four times its size, for smooth edges.
ARROW = [(0, 0), (0, 17), (4, 13.2), (6.7, 19.4), (9.4, 18.2), (6.8, 12.2), (12.2, 12.2)]


def font(size):
    for name in FONTS:
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            pass
    sys.exit("No font for the captions was found: add one to FONTS.")


def pointer(size=1.35, k=4):
    big = Image.new("RGBA", (30 * k, 40 * k))
    points = [((x * size + 2) * k, (y * size + 2) * k) for x, y in ARROW]
    d = ImageDraw.Draw(big)
    d.polygon(points, fill="white")
    d.line(points + points[:2], fill="black", width=int(1.4 * k), joint="curve")
    return big.resize((30, 40), Image.LANCZOS)


def dress(job):
    """One picture with its caption under it and the pointer over it."""
    path, moment, ripple, step, steps = job
    shot = Image.open(path).convert("RGB")
    w, h = shot.size
    out = Image.new("RGB", (w, h + BAR), (24, 24, 26))
    out.paste(shot)
    d = ImageDraw.Draw(out)
    d.rectangle((0, h, w * step / steps, h + 3), fill=ACCENT)
    d.text((w / 2, h + 3 + (BAR - 3) / 2), moment["caption"], font=font(19), fill="white", anchor="mm")
    x, y = moment["x"], moment["y"]
    if ripple:
        ring = Image.new("RGBA", out.size)
        r = 9 + 5 * ripple
        ImageDraw.Draw(ring).ellipse((x - r, y - r, x + r, y + r), outline=(255, 190, 120, 255 - 55 * ripple), width=4)
        out.paste(ring, (0, 0), ring)
    arrow = pointer()
    out.paste(arrow, (round(x) - 2, round(y) - 2), arrow)
    return out


def film(folder):
    moments = [json.loads(line) for line in open(folder / "log.jsonl", encoding="utf-8")]
    captions = [c for i, c in enumerate(m["caption"] for m in moments) if i == 0 or c != moments[i - 1]["caption"]]
    jobs, ripple, step, before = [], 0, 0, None
    for i, m in enumerate(moments):
        pressed = m["down"] and not (i and moments[i - 1]["down"])
        ripple = 1 if pressed else ripple + 1 if 0 < ripple < 4 else 0
        if m["caption"] != before:
            step, before = step + 1, m["caption"]
        jobs.append((folder / f"{i:05}.png", m, ripple, step, len(captions)))
    with ProcessPoolExecutor(max_workers=min(8, os.cpu_count() or 1)) as pool:
        frames = list(pool.map(dress, jobs, chunksize=8))
    # Equal neighbours become one picture that stays longer.
    film, count = [frames[0]], [1]
    for frame in frames[1:]:
        if frame.tobytes() == film[-1].tobytes():
            count[-1] += 1
        else:
            film.append(frame)
            count.append(1)
    # A little longer on the last picture, for a round length.
    count[-1] += max(0, SECONDS * FPS - sum(count))
    return film, count


def times(count):
    """How long each picture stays, in whole ms; what is left over is carried."""
    out, done, shown = [], 0, 0
    for n in count:
        done += n
        end = round(done * 1000 / FPS)
        out.append(end - shown)
        shown = end
    return out


def save_webp(frames, count, path):
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=times(count), loop=0, quality=78, method=4, minimize_size=True)


def main():
    lang = sys.argv[1] if len(sys.argv) > 1 else "pt-BR"
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "docs/img"
    if not features.check("webp"):
        sys.exit("This Pillow can't write WebP.")
    program = ROOT / "target/debug" / ("mao-sshclient.exe" if os.name == "nt" else "mao-sshclient")
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="mao-video-") as folder:
        folder = Path(folder)
        command = [program, "--demo", "video", "--lang", lang, "--vault", folder / "vault.json"]
        subprocess.run(command, env={**os.environ, "VIDEO_FRAMES": str(folder)}, check=True)
        frames, count = film(folder)
    path = out / f"demo-{lang}.webp"
    save_webp(frames, count, path)
    print(f"{path}: {path.stat().st_size / 1e6:.1f} MB, {sum(count) / FPS:.1f} s, {len(frames)} pictures")


if __name__ == "__main__":
    main()
