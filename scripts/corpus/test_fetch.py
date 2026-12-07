#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for fetch.py that require no network access. Run: python3 -I scripts/corpus/test_fetch.py"""
import copy
import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_fetch", HERE / "fetch.py")
fetch = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(fetch)

ITEM = {
    "id": "sample_video",
    "file": "sample.mkv",
    "url": "https://example.com/sample.mkv",
    "license": "CC-BY-4.0",
    "redistribution": "mirror allowed",
    "size": 100,
    "sha256": "a" * 64,
    "expect": {
        "container": "matroska",
        "duration": 5.0,
        "streams": [
            {"codec_type": "video", "codec_name": "h264", "width": 640, "height": 360},
            {"codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": 48000},
        ],
    },
}


def fake_probe(**over):
    data = {
        "format": {"format_name": "matroska,webm", "duration": "5.020000"},
        "streams": [
            {"codec_type": "video", "codec_name": "h264", "width": 640, "height": 360},
            {"codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": 48000},
        ],
    }
    data.update(over)
    return data


class ManifestTests(unittest.TestCase):
    def test_shipped_manifest_is_valid(self):
        items = fetch.load_manifest()
        self.assertEqual(fetch.validate_manifest(items), [])
        self.assertGreaterEqual(len(items), 5)
        self.assertLessEqual(len(items), 12)

    def test_valid_item(self):
        self.assertEqual(fetch.validate_manifest([ITEM]), [])

    def test_missing_field(self):
        bad = copy.deepcopy(ITEM)
        del bad["sha256"]
        self.assertTrue(any("missing field 'sha256'" in e for e in fetch.validate_manifest([bad])))

    def test_duplicate_id_and_file(self):
        errs = fetch.validate_manifest([ITEM, copy.deepcopy(ITEM)])
        self.assertTrue(any("duplicate id" in e for e in errs))
        self.assertTrue(any("duplicate file" in e for e in errs))

    def test_invalid_url(self):
        bad = copy.deepcopy(ITEM)
        bad["url"] = "ftp://example.com/test.mkv"
        self.assertTrue(any("http or https" in e for e in fetch.validate_manifest([bad])))

    def test_invalid_size(self):
        bad = copy.deepcopy(ITEM)
        bad["size"] = -5
        self.assertTrue(any("positive integer" in e for e in fetch.validate_manifest([bad])))

    def test_invalid_sha256(self):
        bad = copy.deepcopy(ITEM)
        bad["sha256"] = "invalid_hash"
        self.assertTrue(any("64-character hex" in e for e in fetch.validate_manifest([bad])))

    def test_invalid_redistribution(self):
        bad = copy.deepcopy(ITEM)
        bad["redistribution"] = "public domain"
        self.assertTrue(any("redistribution" in e for e in fetch.validate_manifest([bad])))

    def test_empty_manifest(self):
        self.assertTrue(fetch.validate_manifest([]))


class CompareTests(unittest.TestCase):
    def test_match(self):
        self.assertEqual(fetch.compare(ITEM, fake_probe()), [])

    def test_wrong_container(self):
        data = fake_probe(format={"format_name": "mp4", "duration": "5.0"})
        problems = fetch.compare(ITEM, data)
        self.assertTrue(any("container is 'mp4', expected 'matroska'" in p for p in problems))

    def test_duration_out_of_tolerance(self):
        data = fake_probe(format={"format_name": "matroska", "duration": "5.5"})
        problems = fetch.compare(ITEM, data)
        self.assertTrue(any("duration 5.500 s" in p for p in problems))

    def test_missing_stream(self):
        data = fake_probe()
        data["streams"].pop()
        problems = fetch.compare(ITEM, data)
        self.assertTrue(any("1 stream(s), expected 2" in p for p in problems))

    def test_stream_property_mismatch(self):
        data = fake_probe()
        data["streams"][0]["codec_name"] = "hevc"
        problems = fetch.compare(ITEM, data)
        self.assertTrue(any("stream 0 codec_name is 'hevc', expected 'h264'" in p for p in problems))

    def test_optional_duration(self):
        item = copy.deepcopy(ITEM)
        item["expect"]["duration"] = None
        data = fake_probe(format={"format_name": "matroska"})
        self.assertEqual(fetch.compare(item, data), [])


class FetchLogicTests(unittest.TestCase):
    def test_select_items(self):
        items = [copy.deepcopy(ITEM), dict(ITEM, id="other", file="other.mkv")]
        self.assertEqual(len(fetch.select(items, None)), 2)
        selected = fetch.select(items, "sample_video")
        self.assertEqual(len(selected), 1)
        self.assertEqual(selected[0]["id"], "sample_video")

    def test_select_unknown_raises(self):
        with self.assertRaises(SystemExit):
            fetch.select([ITEM], "unknown_id")

    def test_already_verified(self):
        with tempfile.TemporaryDirectory() as d:
            content = b"sample media data 1234567890"
            size = len(content)
            sha = hashlib.sha256(content).hexdigest()
            target = Path(d) / "test.mkv"
            target.write_bytes(content)

            ok, msg = fetch.download_file("https://example.com/test.mkv", target, size, sha)
            self.assertTrue(ok)
            self.assertEqual(msg, "already verified")

    @patch("urllib.request.urlopen")
    def test_download_success(self, mock_urlopen):
        content = b"mock content stream"
        size = len(content)
        sha = hashlib.sha256(content).hexdigest()

        mock_resp = MagicMock()
        mock_resp.read.side_effect = [content, b""]
        mock_resp.status = 200
        mock_resp.__enter__.return_value = mock_resp
        mock_urlopen.return_value = mock_resp

        with tempfile.TemporaryDirectory() as d:
            target = Path(d) / "new_file.mkv"
            ok, msg = fetch.download_file("https://example.com/mock.mkv", target, size, sha)
            self.assertTrue(ok)
            self.assertEqual(msg, "downloaded and verified")
            self.assertTrue(target.is_file())
            self.assertEqual(target.read_bytes(), content)

    @patch("urllib.request.urlopen")
    def test_download_sha_mismatch(self, mock_urlopen):
        content = b"corrupted data"
        size = len(content)
        wrong_sha = "0" * 64

        mock_resp = MagicMock()
        mock_resp.read.side_effect = [content, b""]
        mock_resp.status = 200
        mock_resp.__enter__.return_value = mock_resp
        mock_urlopen.return_value = mock_resp

        with tempfile.TemporaryDirectory() as d:
            target = Path(d) / "bad_file.mkv"
            ok, msg = fetch.download_file("https://example.com/bad.mkv", target, size, wrong_sha)
            self.assertFalse(ok)
            self.assertIn("SHA-256 mismatch", msg)
            self.assertFalse(target.is_file())


if __name__ == "__main__":
    unittest.main()
