// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The header reader of the loopback HTTP client (`read_response_head`) on its own: the stable
//! stand-in for the `http_response` fuzz target (every byte of a valid answer set to 0x00, 0xFF and flipped, every
//! truncation; each returns a result) and the answers it must refuse.

use sme_cli::input::read_response_head;

const GOOD: &str = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1023/4096\r\nContent-Length: 1024\r\n\
                    Content-Type: video/mp4\r\n\r\n";

fn head(text: &[u8]) -> std::io::Result<u64> {
    let mut reader = text;
    read_response_head(&mut reader, 0, 1023, None)
}

#[test]
fn a_valid_answer_gives_the_resource_length_and_leaves_the_body() {
    let mut with_body = GOOD.as_bytes().to_vec();
    with_body.extend_from_slice(b"BODY");
    let mut reader = with_body.as_slice();
    assert_eq!(read_response_head(&mut reader, 0, 1023, None).expect("valid"), 4096);
    assert_eq!(reader, b"BODY");
    let mut reader = GOOD.as_bytes();
    assert!(
        read_response_head(&mut reader, 0, 1023, Some(4097)).is_err(),
        "changed length"
    );
}

#[test]
fn every_mutation_and_truncation_of_a_valid_answer_returns_a_result() {
    let original = GOOD.as_bytes();
    let mut data = original.to_vec();
    for at in 0..data.len() {
        for value in [0x00, 0xFF, original[at] ^ 0x80] {
            data[at] = value;
            if let Ok(total) = head(&data) {
                assert!(total > 1023, "byte {at} = {value:#04x}: total {total}");
            }
        }
        data[at] = original[at];
        assert!(head(&original[..at]).is_err(), "cut at {at}");
    }
}

/// D17 S22: answers that disagree with themselves or bend the number syntax are refused, not half-believed.
#[test]
fn duplicate_headers_and_signed_numbers_are_refused() {
    let refused = [
        GOOD.replace(
            "Content-Length: 1024\r\n",
            "Content-Length: 1024\r\nContent-Length: 9\r\n",
        ),
        GOOD.replace(
            "Content-Range: bytes 0-1023/4096\r\n",
            "Content-Range: bytes 0-1023/4096\r\ncontent-range: bytes 0-1023/9999\r\n",
        ),
        GOOD.replace("Content-Length: 1024", "Content-Length: +1024"),
        GOOD.replace("bytes 0-1023/4096", "bytes +0-1023/4096"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0-1023/+4096"),
        GOOD.replace("Content-Length: 1024", "Content-Length: "),
    ];
    for text in refused {
        assert!(head(text.as_bytes()).is_err(), "{text:?}");
    }
}

#[test]
fn refusals_of_status_codings_and_ranges() {
    let refused = [
        GOOD.replace("206 Partial Content", "200 OK"),
        GOOD.replace("HTTP/1.1", "HTTP/2"),
        GOOD.replace("Content-Type: video/mp4", "Transfer-Encoding: chunked"),
        GOOD.replace("Content-Type: video/mp4", "Content-Encoding: gzip"),
        GOOD.replace("bytes 0-1023/4096", "bytes 1-1024/4096"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0-1023/1023"),
        GOOD.replace("bytes 0-1023/4096", "bytes */4096"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0-1023/99999999999999999"),
        GOOD.replace("Content-Length: 1024", "Content-Length: 1023"),
        GOOD.replace("Content-Range: bytes 0-1023/4096\r\n", ""),
        GOOD.replace("Content-Type: video/mp4", "no colon here"),
        // one case per remaining refusal.
        GOOD.replace("bytes 0-1023/4096", "items 0-1023/4096"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0-1023"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0/4096"),
        GOOD.replace("bytes 0-1023/4096", "bytes 0-1023/*"),
        GOOD.replace("Content-Length: 1024\r\n", ""),
        GOOD.replace("Content-Length: 1024", "Content-Length: 1024 bytes"),
        GOOD.replace("206 Partial Content", "2060 Partial Content"),
        GOOD.replace("\r\n\r\n", "\r\n"),
    ];
    for text in refused {
        assert!(head(text.as_bytes()).is_err(), "{text:?}");
    }
    assert!(head(b"\xff\xfe not text\r\n\r\n").is_err(), "not UTF-8");
    // A status line without a reason phrase is still a `206` (RFC 9112 §4 allows an empty one).
    assert!(head(GOOD.replace("206 Partial Content", "206").as_bytes()).is_ok());
}

#[test]
fn a_header_longer_than_the_limit_is_refused_after_reading_at_most_the_limit() {
    let mut long = GOOD.replace("\r\n\r\n", "\r\nX-Pad: ").into_bytes();
    long.extend(std::iter::repeat_n(b'a', 64 * 1024));
    long.extend_from_slice(b"\r\n\r\n");
    let mut reader = long.as_slice();
    assert!(read_response_head(&mut reader, 0, 1023, None).is_err());
    let read = long.len() - reader.len();
    assert!(read <= 16 * 1024, "read {read} bytes of a header");
    // Many short headers count against the same limit.
    let mut many = GOOD.replace("\r\n\r\n", "\r\n").into_bytes();
    for _ in 0..10_000 {
        many.extend_from_slice(b"X: y\r\n");
    }
    many.extend_from_slice(b"\r\n");
    assert!(head(&many).is_err());
}

/// a range longer than one request may be (64 MiB) is refused even when the answer agrees with it,
/// before any body is allocated; one byte less is accepted.
#[test]
fn a_range_longer_than_the_request_limit_is_refused() {
    let limit: u64 = 64 * 1024 * 1024;
    let answer = |last: u64| {
        format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{last}/{}\r\nContent-Length: {}\r\n\r\n",
            limit * 2,
            last + 1
        )
    };
    let mut ok = answer(limit - 1);
    let mut reader = ok.as_bytes();
    assert_eq!(
        read_response_head(&mut reader, 0, limit - 1, None).expect("at the limit"),
        limit * 2
    );
    ok = answer(limit);
    let mut reader = ok.as_bytes();
    assert!(
        read_response_head(&mut reader, 0, limit, None).is_err(),
        "past the limit"
    );
}
