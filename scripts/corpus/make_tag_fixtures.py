#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Builds the tag fixtures `tags_udta.mp4` and `tags_late.mkv` from `tags.mp4` and `tags.mkv`.

`tags.mp4` and `tags.mkv` were made with the reference ffmpeg (see crates/sme-media/tests/fixtures/README.md). The tag
boxes the muxers do not write (legacy `udta` text boxes with language codes, raw text, Macintosh text, number items,
a genre number, QuickTime-style items) and the Matroska tags the muxer does not write (languages, nesting, targets, a
`Tags` element behind the clusters that the `SeekHead` names) are added by hand here, so that every rule of the tag
readers is checked against the reference ffprobe's output for the same bytes.

Usage: make_tag_fixtures.py <fixtures-directory>
"""
import struct
import sys
from pathlib import Path


def box(fourcc: bytes, payload: bytes) -> bytes:
    return struct.pack(">I", 8 + len(payload)) + fourcc + payload


def ilst_item(fourcc: bytes, data_type: int, value: bytes) -> bytes:
    data = struct.pack(">I", 16 + len(value)) + b"data" + struct.pack(">II", data_type, 0) + value
    return box(fourcc, data)


def udta_text(fourcc: bytes, lang: int, text: bytes) -> bytes:
    return box(fourcc, struct.pack(">HH", len(text), lang) + text)


def patch_mp4(src: bytes) -> bytes:
    """Appends boxes to `moov/udta/meta/ilst` and to `moov/udta` of `tags.mp4`, fixing the sizes of the parents."""
    assert src[4:8] == b"ftyp"
    moov_at = src.index(b"moov") - 4
    moov_size = struct.unpack(">I", src[moov_at:moov_at + 4])[0]
    moov = src[moov_at:moov_at + moov_size]
    udta_at = moov.rindex(b"udta") - 4
    udta_size = struct.unpack(">I", moov[udta_at:udta_at + 4])[0]
    assert udta_at + udta_size == len(moov), "udta is the last box of moov"
    udta = moov[udta_at:]
    meta_at = udta.index(b"meta") - 4
    meta_size = struct.unpack(">I", udta[meta_at:meta_at + 4])[0]
    assert meta_at + meta_size == len(udta), "meta is the last box of udta"
    ilst_at = udta.index(b"ilst") - 4
    ilst_size = struct.unpack(">I", udta[ilst_at:ilst_at + 4])[0]
    assert ilst_at + ilst_size == len(udta)

    items = b"".join([
        ilst_item(b"trkn", 0, struct.pack(">HHHH", 0, 3, 10, 0)),          # track 3/10
        ilst_item(b"disk", 0, struct.pack(">HHH", 0, 1, 2)),               # disc 1/2
        ilst_item(b"\xa9wrn", 22, struct.pack(">I", 2024)),                # unsigned number as text
        ilst_item(b"\xa9mak", 21, struct.pack(">h", -7)),                  # signed number as text
        ilst_item(b"\xa9mod", 1, "Café über".encode()),          # UTF-8
        ilst_item(b"cpil", 21, b"\x01"),                                   # number through the int8 helper
        ilst_item(b"rtng", 21, b"\x02"),
        ilst_item(b"\xa9lyr", 3, b"Caf\x8e"),                              # Macintosh text type
        ilst_item(b"\xa9grp", 2, "UTF-16".encode("utf-16-be")),            # type FFmpeg skips
        ilst_item(b"\xa9prf", 1, b"Perf\x00Ignored"),                       # text with a NUL
    ])
    ilst = udta[ilst_at:] + items
    ilst = struct.pack(">I", len(ilst)) + ilst[4:]
    meta = udta[meta_at:ilst_at] + ilst
    meta = struct.pack(">I", len(meta)) + meta[4:]
    legacy = b"".join([
        udta_text(b"\xa9ART", 0x1A41, b"Artiste"),                          # language fra: also `artist-fra`
        udta_text(b"\xa9cpy", 0, b"Caf\x8e Mac"),                           # language code 0 (English): Macintosh text
        box(b"\xa9inf", b"raw text without a length"),                      # "UDTA parsing failed retrying raw"
        udta_text(b"\xa9swr", 0x55C4, b"Soft"),                             # language und: no suffixed key
        box(b"xxxx", b"\x00\x01\x00\x00ignored"),                           # no key: ignored
    ])
    new_udta = udta[:meta_at] + meta + legacy
    new_udta = struct.pack(">I", len(new_udta)) + new_udta[4:]
    new_moov = moov[:udta_at] + new_udta
    new_moov = struct.pack(">I", len(new_moov)) + new_moov[4:]
    return src[:moov_at] + new_moov + src[moov_at + moov_size:]


def vint(n: int, width: int = 0) -> bytes:
    """EBML size with the shortest width (or the given one)."""
    w = width or next(w for w in range(1, 9) if n < (1 << (7 * w)) - 1)
    return ((1 << (7 * w)) | n).to_bytes(w, "big")


def el(id_: bytes, payload: bytes) -> bytes:
    return id_ + vint(len(payload)) + payload


def s(id_: bytes, text: str) -> bytes:
    return el(id_, text.encode())


def u(id_: bytes, value: int) -> bytes:
    return el(id_, value.to_bytes(max(1, (value.bit_length() + 7) // 8), "big"))


def simple(name: str, string: str | None = None, lang: str | None = None, default: int | None = None,
           subs: bytes = b"") -> bytes:
    body = s(b"\x45\xa3", name)
    if string is not None:
        body += s(b"\x44\x87", string)
    if lang is not None:
        body += s(b"\x44\x7a", lang)
    if default is not None:
        body += u(b"\x44\x84", default)
    return el(b"\x67\xc8", body + subs)


def tag(targets: bytes | None, *simples: bytes) -> bytes:
    body = b"".join(simples)
    if targets is not None:
        body = el(b"\x63\xc0", targets) + body
    return el(b"\x73\x73", body)


def patch_mkv(src: bytes) -> bytes:
    """Appends a `Tags` element behind the clusters and points the `SeekHead` entry for `Tags` at it."""
    seg_at = src.index(b"\x18\x53\x80\x67")
    assert src[seg_at + 4] == 0x01, "8-byte segment size"
    seg_data = seg_at + 12
    audio_uid = None
    tracks_at = src.index(b"\x16\x54\xae\x6b")
    pos = tracks_at
    uids = []
    while True:
        pos = src.find(b"\x73\xc5\x88", pos + 1)
        if pos < 0 or pos > tracks_at + 600:
            break
        uids.append(src[pos + 3:pos + 11])
    audio_uid = int.from_bytes(uids[1], "big")
    sub = simple("SUB", "sub value")
    tags = el(b"\x12\x54\xc3\x67", b"".join([
        tag(s(b"\x63\xca", "ALBUM"), simple("ARTIST2", "Prefixed")),
        tag(b"", simple("TITLE_LANG", "Un titre", "fre", 1, sub)),
        tag(b"", simple("ONLY_LANG", "x", "ger")),
        tag(u(b"\x63\xc5", audio_uid), simple("REPLAYGAIN", "-3.2 dB")),
        tag(b"", simple("LEAD_PERFORMER", "Perf"), simple("PART_NUMBER", "7"), simple("ENCODER", "Case_Replaces")),
        tag(b"", simple("NO_STRING"), simple("ARTIST", "Replaced_Later")),
    ]))
    old_end = len(src)
    out = bytearray(src + tags)
    out[seg_at + 5:seg_at + 12] = (len(out) - seg_data).to_bytes(7, "big")
    # The SeekHead entry for Tags (SeekID 1254C367) gets the position of the new element.
    entry = out.index(b"\x53\xab\x84\x12\x54\xc3\x67\x53\xac\x82")
    out[entry + 10:entry + 12] = (old_end - seg_data).to_bytes(2, "big")
    return bytes(out)


def main() -> None:
    out = Path(sys.argv[1])
    (out / "tags_udta.mp4").write_bytes(patch_mp4((out / "tags.mp4").read_bytes()))
    (out / "tags_late.mkv").write_bytes(patch_mkv((out / "tags.mkv").read_bytes()))


if __name__ == "__main__":
    main()
