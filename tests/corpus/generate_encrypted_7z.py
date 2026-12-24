"""Generate the password-protected 7z samples with 7-Zip.

Run from the repository root:

    python tests/corpus/generate_encrypted_7z.py path/to/7za

Every sample is committed as bytes afterwards; tests never run this file.
7-Zip picks random initialization vectors, so the bytes differ on every run.
The committed files were written by 7-Zip 26.03.

Samples produced in archive/encrypted, with the password "pässwörd 密码":
  solid.7z      LZMA2, several files in one block, an empty file and an empty
                folder. Names are readable without the password.
  names.7z      The same files with encrypted names.
  methods.7z    One block for each of: no encryption, stored, LZMA, PPMd and
                BCJ2 with four packed streams.
"""

import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SEVEN_ZIP = os.path.abspath(sys.argv[1])
PASSWORD = "-ppässwörd 密码"
LARGE = b"".join(b"line %06d of the large member\n" % n for n in range(12000))
# Calls with absolute targets, which BCJ2 moves to streams of their own.
CODE = b"".join(
    b"\x55\x8b\xec\xe8" + (0x4000 - n * 12 & 0xFFFFFFFF).to_bytes(4, "little") + b"\x90\x5d\xc3\x90"
    for n in range(2000)
)


def seven_zip(archive: str, *arguments: str) -> None:
    command = [SEVEN_ZIP, "a", "-t7z", "-mtm=off", "-bso0", "-bsp0", archive, *arguments]
    subprocess.run(command, check=True, stdin=subprocess.DEVNULL)


def write(name: str, data: bytes) -> None:
    os.makedirs(os.path.dirname(name) or ".", exist_ok=True)
    with open(name, "wb") as file:
        file.write(data)


output = os.path.join(HERE, "archive", "encrypted")
with tempfile.TemporaryDirectory() as work:
    os.chdir(work)
    write("folder/large.txt", LARGE)
    write("folder/名字.txt", "内容\n".encode())
    write("small.txt", b"small\n")
    write("empty.txt", b"")
    os.makedirs("empty-folder")
    for name, headers in [("solid.7z", "off"), ("names.7z", "on")]:
        target = os.path.join(output, name)
        if os.path.exists(target):
            os.remove(target)
        members = ["folder", "small.txt", "empty.txt", "empty-folder"]
        seven_zip(target, PASSWORD, f"-mhe={headers}", *members)

    target = os.path.join(output, "methods.7z")
    if os.path.exists(target):
        os.remove(target)
    for name, data, options in [
        ("plain.txt", b"not encrypted\n", []),
        ("stored.txt", b"stored\n", [PASSWORD, "-mx=0"]),
        ("lzma.txt", LARGE, [PASSWORD, "-m0=LZMA"]),
        ("ppmd.txt", LARGE, [PASSWORD, "-m0=PPMd"]),
        (
            "bcj2.bin",
            CODE,
            [PASSWORD, "-m0=BCJ2", "-m1=LZMA", "-m2=LZMA", "-m3=LZMA"]
            + ["-mb0:1", "-mb0s1:2", "-mb0s2:3"],
        ),
    ]:
        write(name, data)
        seven_zip(target, *options, name)
    os.chdir(HERE)
