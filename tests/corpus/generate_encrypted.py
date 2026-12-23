"""Generate the password-protected samples.

Run from the repository root:

    python tests/corpus/generate_encrypted.py path/to/openssl

Every sample is committed as bytes afterwards; tests never run this file. The
encryption is written here from the published specifications, with OpenSSL for
AES and hashlib for the rest, so that it shares no code with Toss.

Samples produced, all with the password "pässwörd 密码" unless noted:
  archive/encrypted/aes.zip        WinZip AES. Members cover AES-128, 192 and
                                   256, AE-1 and AE-2, stored and deflated
                                   data, an empty file and a plain member.
  archive/encrypted/zipcrypto.zip  The older ZIP encryption, with the check
                                   byte taken from the CRC and from the time.
  pdf/rc4-128.pdf                  Revision 3. Password "toss".
  pdf/aes-256.pdf                  Revision 6. User password "pässwörd 密码",
                                   owner password "owner".
"""

import hashlib
import hmac
import os
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
OPENSSL = sys.argv[1]
PASSWORD = "pässwörd 密码".encode()
LARGE = b"".join(b"line %06d of the large member\n" % n for n in range(12000))


def fixed(label: str, length: int) -> bytes:
    """Repeatable bytes in place of random ones."""
    return hashlib.shake_128(label.encode()).digest(length)


def aes(mode: str, key: bytes, data: bytes, iv: bytes = b"") -> bytes:
    command = [OPENSSL, "enc", f"-aes-{len(key) * 8}-{mode}", "-nopad", "-K", key.hex()]
    if iv:
        command += ["-iv", iv.hex()]
    return subprocess.run(command, input=data, capture_output=True, check=True).stdout


# ZIP


def deflate(data: bytes) -> bytes:
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    return packer.compress(data) + packer.flush()


def winzip_aes(name: str, data: bytes, strength: int) -> bytes:
    size = 8 + 8 * strength
    salt = fixed(name, size // 2)
    keys = hashlib.pbkdf2_hmac("sha1", PASSWORD, salt, 1000, size * 2 + 2)
    # A little-endian counter starting at 1, unlike the usual CTR mode.
    blocks = (len(data) + 15) // 16
    counters = b"".join((n + 1).to_bytes(16, "little") for n in range(blocks))
    stream = aes("ecb", keys[:size], counters) if counters else b""
    sealed = bytes(a ^ b for a, b in zip(data, stream))
    code = hmac.digest(keys[size : size * 2], sealed, "sha1")[:10]
    return salt + keys[size * 2 :] + sealed + code


def zipcrypto(name: str, data: bytes, check: int) -> bytes:
    table = []
    for n in range(256):
        for _ in range(8):
            n = n >> 1 ^ (0xEDB88320 if n & 1 else 0)
        table.append(n)
    keys = [0x12345678, 0x23456789, 0x34567890]

    def update(byte: int) -> None:
        keys[0] = keys[0] >> 8 ^ table[(keys[0] ^ byte) & 0xFF]
        keys[1] = ((keys[1] + (keys[0] & 0xFF)) * 134775813 + 1) & 0xFFFFFFFF
        keys[2] = keys[2] >> 8 ^ table[(keys[2] ^ keys[1] >> 24) & 0xFF]

    for byte in PASSWORD:
        update(byte)
    out = bytearray()
    for byte in fixed(name, 11) + bytes([check]) + data:
        temp = keys[2] | 2
        out.append(byte ^ (temp * (temp ^ 1) >> 8 & 0xFF))
        update(byte)
    return bytes(out)


def write_zip(name: str, members: list[tuple]) -> None:
    """Members are (name, data, method, encryption), where encryption is None,
    "crc" or "time" for the older kind, or (strength, AE version)."""
    body, central = bytearray(), bytearray()
    date, time = 0x5D98, 0x6A21
    for path, data, method, kind in members:
        crc, flags, extra, stored_method = zlib.crc32(data), 0x800, b"", method
        packed = deflate(data) if method == 8 else data
        descriptor = b""
        if isinstance(kind, tuple):
            strength, version = kind
            flags |= 1
            packed = winzip_aes(path, packed, strength)
            extra = struct.pack("<HHH2sBH", 0x9901, 7, version, b"AE", strength, method)
            stored_method = 99
            if version == 2:
                crc = 0
        elif kind:
            flags |= 1
            check = crc >> 24
            if kind == "time":
                # Sizes follow the data, so the CRC is not known beforehand.
                flags |= 8
                check = time >> 8
            packed = zipcrypto(path, packed, check)
            if kind == "time":
                descriptor = struct.pack("<4sIII", b"PK\x07\x08", crc, len(packed), len(data))
        encoded = path.encode()
        known = (0, 0, 0) if descriptor else (crc, len(packed), len(data))
        common = (stored_method, time, date)
        attributes = 0o40755 << 16 | 16 if path.endswith("/") else 0o100644 << 16
        central += struct.pack(
            "<4sHHHHHHIIIHHHHHII", b"PK\x01\x02", 0x0333, 51, flags, *common,
            crc, len(packed), len(data), len(encoded), len(extra), 0, 0, 0, attributes, len(body),
        ) + encoded + extra
        body += struct.pack(
            "<4sHHHHHIIIHH", b"PK\x03\x04", 51, flags, *common, *known, len(encoded), len(extra)
        ) + encoded + extra + packed + descriptor
    end = struct.pack(
        "<4sHHHHIIH", b"PK\x05\x06", 0, 0, len(members), len(members), len(central), len(body), 0
    )
    write(name, bytes(body + central + end))


# PDF

PADDING = bytes.fromhex("28BF4E5E4E758A4164004E56FFFA01082E2E00B6D0683E802F0CA9FE6453697A")
ID = fixed("pdf id", 16)
PERMISSIONS = struct.pack("<i", -4)
CONTENT = b"1 0 0 rg 0 0 40 20 re f"


def rc4(key: bytes, data: bytes) -> bytes:
    state, j = list(range(256)), 0
    for i in range(256):
        j = (j + state[i] + key[i % len(key)]) & 0xFF
        state[i], state[j] = state[j], state[i]
    out, i, j = bytearray(), 0, 0
    for byte in data:
        i = (i + 1) & 0xFF
        j = (j + state[i]) & 0xFF
        state[i], state[j] = state[j], state[i]
        out.append(byte ^ state[(state[i] + state[j]) & 0xFF])
    return bytes(out)


def rc4_rounds(key: bytes, data: bytes) -> bytes:
    for n in range(20):
        data = rc4(bytes(byte ^ n for byte in key), data)
    return data


def write_pdf(name: str, encrypt: str, content: bytes) -> None:
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 40 20] /Resources << >> /Contents 4 0 R >>",
        b"<< /Length %d >>\nstream\n%s\nendstream" % (len(content), content),
        encrypt.encode(),
    ]
    data, offsets = bytearray(b"%PDF-1.7\n"), []
    for number, item in enumerate(objects, 1):
        offsets.append(len(data))
        data += b"%d 0 obj\n%s\nendobj\n" % (number, item)
    start = len(data)
    data += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    data += b"".join(b"%010d 00000 n \n" % offset for offset in offsets)
    data += (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R /Encrypt 5 0 R "
        f"/ID [<{ID.hex()}> <{ID.hex()}>] >>\nstartxref\n{start}\n%%EOF\n"
    ).encode()
    write(name, bytes(data))


def pdf_rc4() -> None:
    user = (b"toss" + PADDING)[:32]
    key = hashlib.md5(user).digest()
    for _ in range(50):
        key = hashlib.md5(key).digest()
    owner_entry = rc4_rounds(key, user)
    key = hashlib.md5(user + owner_entry + PERMISSIONS + ID).digest()
    for _ in range(50):
        key = hashlib.md5(key).digest()
    user_entry = rc4_rounds(key, hashlib.md5(PADDING + ID).digest()) + bytes(16)
    encrypt = (
        f"<< /Filter /Standard /V 2 /R 3 /Length 128 /P -4 "
        f"/O <{owner_entry.hex()}> /U <{user_entry.hex()}> >>"
    )
    object_key = hashlib.md5(key + bytes([4, 0, 0, 0, 0])).digest()
    write_pdf("pdf/rc4-128.pdf", encrypt, rc4(object_key, CONTENT))


def hash_r6(password: bytes, salt: bytes, user: bytes = b"") -> bytes:
    key, n = hashlib.sha256(password + salt + user).digest(), 0
    while True:
        sealed = aes("cbc", key[:16], (password + key + user) * 64, key[16:32])
        digest = ("sha256", "sha384", "sha512")[sum(sealed[:16]) % 3]
        key, n = hashlib.new(digest, sealed).digest(), n + 1
        if n >= 64 and sealed[-1] <= n - 32:
            return key[:32]


def pdf_aes() -> None:
    file_key, zero = fixed("pdf key", 32), bytes(16)
    salts = fixed("pdf salts", 32)
    user = hash_r6(PASSWORD, salts[:8]) + salts[:16]
    user_key = aes("cbc", hash_r6(PASSWORD, salts[8:16]), file_key, zero)
    owner = hash_r6(b"owner", salts[16:24], user) + salts[16:]
    owner_key = aes("cbc", hash_r6(b"owner", salts[24:], user), file_key, zero)
    permissions = aes("ecb", file_key, PERMISSIONS + b"\xff\xff\xff\xffTadb" + fixed("perms", 4))
    encrypt = (
        "<< /Filter /Standard /V 5 /R 6 /Length 256 /P -4 "
        "/CF << /StdCF << /AuthEvent /DocOpen /CFM /AESV3 /Length 32 >> >> "
        "/StmF /StdCF /StrF /StdCF "
        f"/O <{owner.hex()}> /U <{user.hex()}> /OE <{owner_key.hex()}> "
        f"/UE <{user_key.hex()}> /Perms <{permissions.hex()}> >>"
    )
    pad = 16 - len(CONTENT) % 16
    iv = fixed("pdf iv", 16)
    write_pdf("pdf/aes-256.pdf", encrypt, iv + aes("cbc", file_key, CONTENT + bytes([pad]) * pad, iv))


def write(name: str, data: bytes) -> None:
    path = os.path.join(HERE, *name.split("/"))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as file:
        file.write(data)
    print(f"wrote {name} ({len(data)} B)")


write_zip(
    "archive/encrypted/aes.zip",
    [
        ("folder/", b"", 0, None),
        ("folder/large.txt", LARGE, 8, (3, 2)),
        ("folder/small-192.txt", b"AES-192, stored\n", 0, (2, 2)),
        ("folder/small-128.txt", b"AES-128, deflated\n", 8, (1, 1)),
        ("empty.txt", b"", 0, (3, 2)),
        ("plain.txt", b"not encrypted\n", 0, None),
    ],
)
write_zip(
    "archive/encrypted/zipcrypto.zip",
    [
        ("plain.txt", b"not encrypted\n", 0, None),
        ("large.txt", LARGE, 8, "crc"),
        ("stored.txt", b"stored\n", 0, "crc"),
        ("streamed.txt", b"sizes after the data\n", 8, "time"),
    ],
)
pdf_rc4()
pdf_aes()
