"""Checks the packed Mac application without a Mac: every block of the program, its information
file and its resources against the signature inside.   Usage: check_mac_signature.py <file.zip>
"""

import hashlib
import plistlib
import struct
import sys
import zipfile

z = zipfile.ZipFile(sys.argv[1])
names = {n.split("Contents/", 1)[1]: n for n in z.namelist()}
program = z.read(names["MacOS/mao-sshclient"])
magic, cpu, _, kind, commands, _, _, _ = struct.unpack_from("<8I", program)
assert (magic, cpu, kind) == (0xFEEDFACF, 0x0100000C, 2), "not a program for Apple processors"

at, start = 32, None
for _ in range(commands):
    command, size = struct.unpack_from("<2I", program, at)
    if command == 0x1D:
        start, length = struct.unpack_from("<2I", program, at + 8)
    at += size
assert start and start + length == len(program), "the signature must be the last thing"

blobs = {}
_, _, count = struct.unpack_from(">3I", program, start)
for i in range(count):
    slot, offset = struct.unpack_from(">2I", program, start + 12 + 8 * i)
    size = struct.unpack_from(">I", program, start + offset + 4)[0]
    blobs[slot] = program[start + offset : start + offset + size]

directory = blobs[0]
_, _, _, flags, hashes, name, special, code, limit = struct.unpack_from(">9I", directory)
hash_size, hash_kind, _, page = struct.unpack_from("4B", directory, 36)
assert hash_kind == 2 and flags & 2, "ad hoc, with SHA-256"
assert limit == start
page = 1 << page


def written(slot):
    return directory[hashes + slot * hash_size : hashes + (slot + 1) * hash_size]


assert code == -(-limit // page)
for i in range(code):
    block = program[i * page : min((i + 1) * page, limit)]
    assert hashlib.sha256(block).digest() == written(i), f"block {i}"
resources = z.read(names["_CodeSignature/CodeResources"])
for slot, data in ((1, z.read(names["Info.plist"])), (2, blobs[2]), (3, resources)):
    assert special >= slot and hashlib.sha256(data).digest() == written(-slot), f"part {slot}"
listed = plistlib.loads(resources)["files2"]
for path, entry in listed.items():
    assert hashlib.sha256(z.read(names[path])).digest() == entry["hash2"], path
assert "Resources/mao-sshclient.icns" in listed
mode = z.getinfo(names["MacOS/mao-sshclient"]).external_attr >> 16
assert mode & 0o111, "marked as a program"
print(f"signature right: {code} blocks, {special} parts, {len(listed)} resource(s), {directory[name:].split(bytes(1))[0].decode()}")
