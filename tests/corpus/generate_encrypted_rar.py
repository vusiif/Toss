"""Generate the password-protected RAR samples with WinRAR.

Run from the repository root:

    python tests/corpus/generate_encrypted_rar.py "path/to/Rar.exe"

Every sample is committed as bytes afterwards; tests never run this file.
WinRAR picks random salts, so the bytes differ on every run. The committed
files were written by WinRAR 7.23, which only writes RAR 5.

Samples produced in archive/encrypted, with the password "pässwörd 密码":
  solid.rar     Several files in one solid stream, an empty file and an empty
                folder. Names are readable without the password.
  names.rar     The same files, not solid, with encrypted names and BLAKE2sp
                checksums.
  mixed.rar     One file without encryption, one stored and one compressed.
  split.rar     The first of several volumes.

The RAR 3 and 4 samples cannot be made with current software. They come from
the test data of the `rars` crate 0.12.3 (Apache-2.0,
https://github.com/bitplane/rars), under these names there:
  rar3.rar          encrypted/per_file_rar300_password.rar ("password")
  rar4-names.rar    encrypted/header_rar420_password.rar ("password")
  rar4-mixed.rar    encrypted/rar4_mixed_visible_names_password.rar
                    ("known-pass")
"""

import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
RAR = os.path.abspath(sys.argv[1])
PASSWORD = "pässwörd 密码"
LARGE = b"".join(b"line %06d of the large member\n" % n for n in range(12000))


def rar(archive: str, *arguments: str) -> None:
    # No times or attributes of the machine that packed.
    command = [RAR, "a", "-idq", "-ma5", "-cfg-", "-tsm-", "-tsc-", "-tsa-", *arguments]
    index = command.index("--")
    command.insert(index + 1, archive)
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
    members = ["folder", "small.txt", "empty.txt", "empty-folder"]
    rar("solid.rar", "-r", "-s", f"-p{PASSWORD}", "--", *members)
    rar("names.rar", "-r", "-s-", "-htb", f"-hp{PASSWORD}", "--", *members)

    write("plain.txt", b"not encrypted\n")
    write("stored.txt", b"stored\n")
    rar("mixed.rar", "--", "plain.txt")
    rar("mixed.rar", "-m0", f"-p{PASSWORD}", "--", "stored.txt")
    rar("mixed.rar", f"-p{PASSWORD}", "--", "folder/large.txt")

    rar("split.rar", "-m0", "-v2k", f"-p{PASSWORD}", "--", "folder/large.txt")
    first = min(name for name in os.listdir() if name.startswith("split.part"))
    os.replace(first, "split.rar")
    for name in ["solid.rar", "names.rar", "mixed.rar", "split.rar"]:
        shutil.copyfile(name, os.path.join(output, name))
    os.chdir(HERE)
