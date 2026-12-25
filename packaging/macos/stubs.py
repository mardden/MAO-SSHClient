"""Tells the linker where a Mac keeps its own libraries, to build for it from another system.

Only the public addresses of the libraries are written; nothing here comes from Apple's kit. The
functions themselves are found by the Mac when the program starts.   Usage: stubs.py <folder>
"""

import pathlib
import sys

FRAMEWORKS = {
    "AppKit": "C",
    "ApplicationServices": "A",
    "Carbon": "A",
    "CoreFoundation": "A",
    "CoreGraphics": "A",
    "CoreVideo": "A",
    "Foundation": "C",
    "OpenGL": "A",
    "Security": "A",
    "UniformTypeIdentifiers": "A",
}
LIBRARIES = {"libobjc": "libobjc.A", "libiconv": "libiconv.2"}

TEXT = """--- !tapi-tbd
tbd-version:     4
targets:         [ arm64-macos ]
install-name:    '{name}'
exports:
  - targets:         [ arm64-macos ]
    symbols:         [ _mao_sshclient_unused_{short} ]
...
"""


def write(path: pathlib.Path, name: str, short: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(TEXT.format(name=name, short=short))


root = pathlib.Path(sys.argv[1])
for f, version in FRAMEWORKS.items():
    folder = f"System/Library/Frameworks/{f}.framework"
    write(root / folder / f"{f}.tbd", f"/{folder}/Versions/{version}/{f}", f)
for short, full in LIBRARIES.items():
    write(root / f"usr/lib/{short}.tbd", f"/usr/lib/{full}.dylib", short)
