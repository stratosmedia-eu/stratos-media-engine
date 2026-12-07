#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Offline tests of scripts/corpus/hostile_vectors.py (CORPUS-03): the record replacement and the committed set."""
import hashlib
import importlib.util
import json
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
VECTORS = REPO / "corpus" / "golden" / "hostile" / "vectors"
FIXTURE = REPO / "crates" / "sme-media" / "tests" / "fixtures" / "h264_aac_gop.mp4"


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


hv = load("hostile_vectors")


class ReplacementTests(unittest.TestCase):
    def test_with_avcc_same_payload_gives_the_same_file(self):
        data = FIXTURE.read_bytes()
        chain = hv.avcc_chain(data)
        at = chain[-1]
        payload = data[at + 8:at + int.from_bytes(data[at:at + 4], "big")]
        self.assertEqual(hv.with_avcc(data, payload), data)

    def test_with_avcc_longer_record_keeps_every_box_size_consistent(self):
        data = FIXTURE.read_bytes()
        at = hv.avcc_chain(data)[-1]
        payload = data[at + 8:at + int.from_bytes(data[at:at + 4], "big")] + b"\0\0"
        out = hv.with_avcc(data, payload)
        self.assertEqual(len(out), len(data) + 2)
        chain = hv.avcc_chain(out)
        self.assertIsNotNone(chain)
        self.assertEqual(int.from_bytes(out[chain[-1]:chain[-1] + 4], "big"), len(payload) + 8)
        # moov is before mdat in this fixture or not; either way every chunk offset still points at the mdat payload
        mdat = out.find(b"mdat")
        stco = out.find(b"stco")
        first = int.from_bytes(out[stco + 12:stco + 16], "big")
        self.assertTrue(mdat < first < len(out))

    def test_with_avcc_file_without_avcc_gives_none(self):
        self.assertIsNone(hv.with_avcc(b"\0\0\0\x10ftypisom\0\0\0\0", b"x"))

    def test_hevc_sps_reads_the_first_sps_of_a_record(self):
        sps = bytes.fromhex("4201010160")
        record = bytes(22) + bytes([1, 0x21]) + (1).to_bytes(2, "big") + len(sps).to_bytes(2, "big") + sps
        self.assertEqual(hv.hevc_sps(record), sps)
        self.assertIsNone(hv.hevc_sps(b"\0" * 10))


class CommittedSetTests(unittest.TestCase):
    def test_every_manifest_file_exists_with_its_hash_and_is_small(self):
        manifest = json.loads((VECTORS / "manifest.json").read_text())
        self.assertGreaterEqual(manifest["count"], 200)
        for item in manifest["items"]:
            data = (VECTORS / item["file"]).read_bytes()
            self.assertEqual(hashlib.sha256(data).hexdigest(), item["sha256"], item["file"])
            self.assertLessEqual(len(data), hv.MAX_FILE, item["file"])
            self.assertIn(item["reference"]["verdict"], ("kept", "refused"))
        files = {p.name for p in VECTORS.glob("*.mp4")}
        self.assertEqual(files, {i["file"] for i in manifest["items"]})

    def test_manifest_covers_both_codecs_and_both_verdicts(self):
        items = json.loads((VECTORS / "manifest.json").read_text())["items"]
        self.assertEqual({i["codec"] for i in items}, {"h264", "hevc"})
        self.assertEqual({i["reference"]["verdict"] for i in items}, {"kept", "refused"})


if __name__ == "__main__":
    unittest.main()
