#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Rewrite the Opus track of a Matroska file so its blocks have no BlockDuration.

Usage: python3 -I opus_no_block_duration.py <in.mkv> <out.mkv>

Every BlockGroup of the Opus track that holds only a Block and a BlockDuration becomes a SimpleBlock with the same
payload (keyframe flag set: Opus packets are all key frames). Other tracks are copied unchanged. Clusters and the
Segment get new sizes (8-byte vints); SeekHead, Void and Cues are dropped, because their offsets would move.
Only the EBML elements this needs are read; anything else is copied byte for byte. Exits 2 on a file it does not
understand (no Opus track, unknown sizes).
"""
import sys

SEGMENT, CLUSTER, TRACKS, TRACK_ENTRY, BLOCK_GROUP = 0x18538067, 0x1F43B675, 0x1654AE6B, 0xAE, 0xA0
BLOCK, BLOCK_DURATION, SIMPLE_BLOCK = 0xA1, 0x9B, 0xA3
TRACK_NUMBER, CODEC_ID, OPUS_CODEC = 0xD7, 0x86, b"A_OPUS"
DROP = {0x114D9B74, 0x1C53BB6B, 0xEC}  # SeekHead, Cues, Void


def read_id(data, i):
    first = data[i]
    n = 1 + (8 - first.bit_length()) if first else 0
    if n == 0 or n > 4:
        raise ValueError("bad id")
    return int.from_bytes(data[i:i + n], "big"), i + n


def read_size(data, i):
    first = data[i]
    n = 8 - first.bit_length() + 1
    if n > 8:
        raise ValueError("bad size")
    raw = int.from_bytes(data[i:i + n], "big")
    value = raw & ((1 << (7 * n)) - 1)
    if value == (1 << (7 * n)) - 1:
        raise ValueError("unknown size")
    return value, i + n


def elements(data, start, end):
    i = start
    while i < end:
        eid, j = read_id(data, i)
        size, k = read_size(data, j)
        yield eid, i, k, k + size
        i = k + size


def vint_size(n):
    return bytes([0x01]) + n.to_bytes(7, "big")


def element(eid, payload):
    return eid.to_bytes((eid.bit_length() + 7) // 8, "big") + vint_size(len(payload)) + payload


def opus_track(data, start, end):
    for eid, s, body, e in elements(data, start, end):
        if eid == SEGMENT:
            found = opus_track(data, body, e)
            if found is not None:
                return found
        if eid == TRACKS:
            for tid, ts, tb, te in elements(data, body, e):
                if tid != TRACK_ENTRY:
                    continue
                number = codec = None
                for cid, cs, cb, ce in elements(data, tb, te):
                    if cid == TRACK_NUMBER:
                        number = int.from_bytes(data[cb:ce], "big")
                    elif cid == CODEC_ID:
                        codec = data[cb:ce]
                if codec == OPUS_CODEC:
                    return number
    return None


def rewrite_group(data, body, end, track):
    """The bytes that replace a BlockGroup of the Opus track: a SimpleBlock when it held only a Block and a
    BlockDuration; a BlockGroup without the BlockDuration when it also held other children (DiscardPadding); or None
    when the group is not the Opus track's (copied as it is)."""
    children = list(elements(data, body, end))
    block = [c for c in children if c[0] == BLOCK][0]
    payload = bytes(data[block[2]:block[3]])
    track_no, pos = read_size(payload, 0)
    if track_no != track:
        return None
    rest = [c for c in children if c[0] not in (BLOCK, BLOCK_DURATION)]
    if not rest:
        flags = pos + 2  # after the track number and the 16-bit timecode
        return element(SIMPLE_BLOCK, payload[:flags] + bytes([payload[flags] | 0x80]) + payload[flags + 1:])
    inner = b"".join(data[c[1]:c[3]] for c in children if c[0] != BLOCK_DURATION)
    return element(BLOCK_GROUP, inner)


def rebuild_segment(data, body, end, track):
    out = bytearray()
    for eid, start, cb, ce in elements(data, body, end):
        if eid in DROP:
            continue
        if eid != CLUSTER:
            out += data[start:ce]
            continue
        inner = bytearray()
        for cid, cstart, ib, ie in elements(data, cb, ce):
            if cid == BLOCK_GROUP:
                rewritten = rewrite_group(data, ib, ie, track)
                if rewritten is not None:
                    inner += rewritten
                    continue
            inner += data[cstart:ie]
        out += element(CLUSTER, bytes(inner))
    return out


def main():
    src, dst = sys.argv[1], sys.argv[2]
    data = open(src, "rb").read()
    track = opus_track(data, 0, len(data))
    if track is None:
        print("no Opus track", file=sys.stderr)
        sys.exit(2)
    out = bytearray()
    for eid, start, body, end in elements(data, 0, len(data)):
        if eid == SEGMENT:
            out += element(SEGMENT, bytes(rebuild_segment(data, body, end, track)))
        elif eid not in DROP:
            out += data[start:end]
    open(dst, "wb").write(bytes(out))


if __name__ == "__main__":
    main()
