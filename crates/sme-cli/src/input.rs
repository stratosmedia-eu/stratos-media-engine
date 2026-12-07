// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Where a served command reads its input from: a local path, a `file:` URL, or an `http://` URL on a
//! loopback address, and only when a `-protocol_whitelist` names `http` and `tcp`. `sme` never contacts the network on its own
//! (Stratos D-25): the only host it ever connects to is a loopback IP literal the caller wrote in the command and
//! whitelisted (Stratos serves every input through its loopback listener). No name is resolved, no redirect is
//! followed, no credentials are sent; anything else is a fallback to the configured FFmpeg.
//!
//! The HTTP client is a small HTTP/1.1 reader over `std::net::TcpStream`: one `GET` with a `Range` header per block,
//! `Connection: close`, `206 Partial Content` required, `Content-Range` and `Content-Length` checked against the range
//! asked for and against the length learnt on the first request. Each request has a deadline as a whole
//! ([`REQUEST_DEADLINE`]), not only per socket operation.

use crate::args::{Opt, OptValue};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// Longest URL path and query `sme` sends (a lease URL is short; longer is not Stratos's).
const MAX_TARGET_BYTES: usize = 2048;
/// Bytes of response headers read before the response is refused.
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Smallest block fetched per request; sequential reads then cost one request per block.
const BLOCK_BYTES: u64 = 1024 * 1024;
/// Largest single request: a read larger than a block is fetched whole, up to this limit (memory is allocated only
/// after the response header promised exactly this many bytes).
const MAX_REQUEST_BYTES: u64 = 64 * 1024 * 1024;
/// Largest resource length accepted (16 TiB; well below `i64::MAX`, so offsets stay in range of `Seek`).
const MAX_RESOURCE_BYTES: u64 = 1 << 44;
/// Blocks kept for reuse: a non-interleaved file is read alternately in two places (audio and video), the probe adds
/// the index; a miss beyond these costs a request.
const MAX_KEPT_BLOCKS: usize = 4;
/// Bytes of kept blocks; a block larger than [`BLOCK_BYTES`] (one large read) pushes older blocks out.
const MAX_KEPT_BYTES: usize = 4 * 1024 * 1024;
/// Bytes one reader may fetch, as a multiple of the resource's length (plus one block): reads that jump between more
/// places than are kept, as a hostile index can ask for every sample, end with an error instead of fetching a block per
/// sample.
const FETCH_BUDGET_FACTOR: u64 = 8;
/// Connection set-up limit; a loopback listener answers at once.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Limit for one read or write on the socket.
const IO_TIMEOUT: Duration = Duration::from_secs(15);
/// Limit for one whole request, header and body: a listener that sends a byte just before each
/// read would time out would otherwise hold `sme` for days. 60 s carry the largest request (64 MiB) at about 1 MiB/s,
/// far below a loopback listener reading from a slow disk.
const REQUEST_DEADLINE: Duration = Duration::from_secs(60);

/// An `http://` URL on a loopback address, split for the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpUrl {
    /// The address to connect to.
    pub addr: SocketAddr,
    /// The `Host` header value (`127.0.0.1:8096`).
    pub host: String,
    /// The path and query, starting with `/`.
    pub target: String,
}

/// A place `sme` reads an input from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// A local file (the path with any `file:` prefix removed).
    File(String),
    /// A loopback HTTP resource.
    Http(HttpUrl),
}

pub use sme_core::{format_url_for_output, has_protocol};

/// The value of the `-protocol_whitelist` option among `options`, if there is one. A repeated option gives the empty
/// list, which names no protocol (E06 F1: FFmpeg takes the last one; `sme` does not choose, and the route
/// sends such a command to FFmpeg).
pub fn whitelist(options: &[Opt]) -> Option<&str> {
    let mut lists = options.iter().filter(|o| o.name == "protocol_whitelist");
    let first = lists.next()?;
    if lists.next().is_some() {
        return Some("");
    }
    match &first.value {
        OptValue::Text(text) => Some(text.as_str()),
        _ => Some(""),
    }
}

/// True when `list` (`http,tcp`) names every one of `protocols`. Without a list, local files are allowed (FFmpeg's
/// default) but the network is not: `sme` reads HTTP only when the caller named it (Stratos always
/// sends `-protocol_whitelist`).
fn allows(list: Option<&str>, protocols: &[&str]) -> bool {
    match list {
        None => protocols == ["file"],
        Some(list) => protocols.iter().all(|p| list.split(',').any(|item| item == *p)),
    }
}

/// Parses `http://<ip>[:port]/path?query` where the IP literal is a loopback address (127.0.0.0/8 or `::1`; an IPv6
/// literal in brackets, nothing after `]` but `:port`). The authority becomes the `Host` header, so it holds only the
/// literal and digits.
fn parse_loopback_http(url: &str) -> Option<HttpUrl> {
    let rest = url.strip_prefix("http://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if tail.starts_with('#') || tail.contains('#') || authority.contains('@') {
        return None;
    }
    let (ip, port_text) = match authority.strip_prefix('[') {
        Some(inner) => {
            let (ip, after) = inner.split_once(']')?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':')?),
            };
            (IpAddr::V6(ip.parse().ok()?), port)
        }
        None => match authority.split_once(':') {
            Some((ip, port)) => (IpAddr::V4(ip.parse().ok()?), Some(port)),
            None => (IpAddr::V4(authority.parse().ok()?), None),
        },
    };
    if !ip.is_loopback() {
        return None;
    }
    let port: u16 = match port_text {
        Some(text) if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok()?,
        Some(_) => return None,
        None => 80,
    };
    let target = if tail.starts_with('/') {
        tail.to_owned()
    } else {
        format!("/{tail}")
    };
    if target.len() > MAX_TARGET_BYTES || !target.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(HttpUrl {
        addr: SocketAddr::new(ip, port),
        host: authority.to_owned(),
        target,
    })
}

/// Where `url` is read from, or `None` when `sme` does not read it itself (then the command goes to FFmpeg): a
/// protocol other than `file:` and loopback `http:`, `|` (concat), standard input, or a protocol the
/// `-protocol_whitelist` does not name (FFmpeg would refuse it).
pub fn locate(url: &str, whitelist: Option<&str>) -> Option<Location> {
    if url == "-" || url.contains('|') {
        return None;
    }
    if let Some(http) = parse_loopback_http(url) {
        return allows(whitelist, &["http", "tcp"]).then_some(Location::Http(http));
    }
    let path = url.strip_prefix("file:").unwrap_or(url);
    if path.is_empty() || has_protocol(path) {
        return None;
    }
    allows(whitelist, &["file"]).then(|| Location::File(path.to_owned()))
}

/// The local path of an output URL (`index.m3u8`, `file:/dir/index.m3u8`, or `file:index.m3u8` in the working folder),
/// or `None` for a protocol other than `file:`. A `file:` playlist without a folder writes the same playlist and init
/// segment as the plain name (measured with Stratos's line); the segment pattern keeps its `file:` instead
/// (`remux_mode::segment_pattern`), because the reference lists segments by it.
pub fn output_path(url: &str) -> Option<String> {
    if url == "-" || url.contains('|') {
        return None;
    }
    match url.strip_prefix("file:") {
        Some(path) if !path.is_empty() && !has_protocol(path) => Some(path.to_owned()),
        Some(_) => None,
        None => (!has_protocol(url)).then(|| url.to_owned()),
    }
}

/// Where `-progress` writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressTarget {
    /// `pipe:1`: standard output.
    Stdout,
    /// `pipe:2`: standard error.
    Stderr,
    /// A file (created or truncated), given as a path or `file:` URL.
    File(String),
}

/// The target `-progress <url>` names, or `None` for a protocol `sme` does not write (the command then goes to FFmpeg).
pub fn progress_target(url: &str) -> Option<ProgressTarget> {
    match url {
        "pipe:1" => Some(ProgressTarget::Stdout),
        "pipe:2" => Some(ProgressTarget::Stderr),
        _ => output_path(url).map(ProgressTarget::File),
    }
}

/// An opened input: a file, or a loopback HTTP resource read in ranges.
#[derive(Debug)]
pub enum Input {
    /// A local file.
    File(File),
    /// A loopback HTTP resource.
    Http(HttpReader),
}

impl Input {
    /// Opens the location.
    ///
    /// # Errors
    ///
    /// The I/O error of the open, or of the first HTTP request.
    pub fn open(location: &Location) -> io::Result<Self> {
        match location {
            Location::File(path) => File::open(path).map(Self::File),
            Location::Http(url) => HttpReader::open(url).map(Self::Http),
        }
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
            Self::Http(http) => http.read(buf),
        }
    }
}

impl Seek for Input {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        match self {
            Self::File(file) => file.seek(pos),
            Self::Http(http) => http.seek(pos),
        }
    }
}

/// A resource read with `Range` requests; its length is learnt from the first response.
#[derive(Debug)]
pub struct HttpReader {
    url: HttpUrl,
    len: u64,
    pos: u64,
    /// The blocks last fetched with the offset each starts at, the most recently used last.
    blocks: Vec<(u64, Vec<u8>)>,
    /// Bytes fetched so far, against the budget ([`FETCH_BUDGET_FACTOR`]).
    fetched: u64,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// What a `206` response said about itself.
struct Part {
    body: Vec<u8>,
    total: u64,
}

/// A decimal number as HTTP writes one: digits only (Rust's `parse` would also take a leading `+`).
fn http_number(text: &str, what: &str) -> io::Result<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid(what));
    }
    text.parse::<u64>().map_err(|_| invalid(what))
}

/// Reads the status line and headers of the answer to a request for bytes `start..=end` and checks them: `206`,
/// `Content-Range` exactly `start-end/<total>` (`total` equal to the length known from before, if any), and
/// `Content-Length` the range's length, each header at most once; no transfer or content coding. Returns the
/// resource's length; the reader then stands at the body. At most [`MAX_HEADER_BYTES`] are read.
///
/// # Errors
///
/// `InvalidData` for any other answer (the message names the header, never echoes it), or the read's I/O error.
pub fn read_response_head<R: BufRead>(reader: &mut R, start: u64, end: u64, total: Option<u64>) -> io::Result<u64> {
    let mut used = 0usize;
    let mut line = String::new();
    let mut next_line = |reader: &mut R| -> io::Result<String> {
        line.clear();
        let room = u64::try_from(MAX_HEADER_BYTES - used).unwrap_or(0);
        let got = reader.by_ref().take(room).read_line(&mut line)?;
        used += got;
        if got == 0 || !line.ends_with('\n') {
            return Err(invalid("response header ends early or is too long"));
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_owned())
    };

    let status = next_line(reader)?;
    let mut parts = status.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    let code = parts.next().unwrap_or_default();
    if !matches!(version, "HTTP/1.1" | "HTTP/1.0") || code != "206" {
        return Err(invalid("not a 206 Partial Content response"));
    }
    let (mut length, mut range) = (None, None);
    loop {
        let header = next_line(reader)?;
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':').ok_or_else(|| invalid("malformed header"))?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            // A second copy could disagree with the first (D17 S22): refused rather than one of them believed.
            "content-length" if length.is_some() => return Err(invalid("Content-Length given twice")),
            "content-range" if range.is_some() => return Err(invalid("Content-Range given twice")),
            "content-length" => length = Some(http_number(value, "Content-Length")?),
            "content-range" => range = Some(value.to_owned()),
            "transfer-encoding" => return Err(invalid("Transfer-Encoding is not read")),
            "content-encoding" if !value.eq_ignore_ascii_case("identity") => {
                return Err(invalid("Content-Encoding is not read"));
            }
            _ => {}
        }
    }
    // `Content-Range: bytes <first>-<last>/<total>`.
    let range = range.ok_or_else(|| invalid("no Content-Range"))?;
    let spec = range
        .strip_prefix("bytes ")
        .ok_or_else(|| invalid("Content-Range unit"))?;
    let (span, total_text) = spec.split_once('/').ok_or_else(|| invalid("Content-Range"))?;
    let (first, last) = span.split_once('-').ok_or_else(|| invalid("Content-Range"))?;
    let num = |text: &str| http_number(text, "Content-Range number");
    let (first, last, resource) = (num(first)?, num(last)?, num(total_text)?);
    if first != start || last != end || resource > MAX_RESOURCE_BYTES || last >= resource {
        return Err(invalid("Content-Range is not the range asked for"));
    }
    if total.is_some_and(|known| known != resource) {
        return Err(invalid("the resource changed length"));
    }
    let wanted = end - start + 1;
    if wanted > MAX_REQUEST_BYTES || length != Some(wanted) {
        return Err(invalid("Content-Length is not the range's length"));
    }
    Ok(resource)
}

/// A socket whose reads end at a deadline: before each read the timeout is set to what remains (at most
/// [`IO_TIMEOUT`]), and a read past the deadline, or one that times out, fails with `TimedOut`.
struct Deadline {
    stream: TcpStream,
    at: Instant,
}

impl Read for Deadline {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.at.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the request took longer than its deadline",
            ));
        }
        self.stream.set_read_timeout(Some(left.min(IO_TIMEOUT)))?;
        // A timed-out read on a Unix socket reports `WouldBlock`; say what happened.
        self.stream.read(buf).map_err(|err| match err.kind() {
            io::ErrorKind::WouldBlock => io::Error::new(io::ErrorKind::TimedOut, "no answer within the time limit"),
            _ => err,
        })
    }
}

/// Fetches bytes `start..=end` (`end` inside the resource; `total` the length known from before, if any).
fn fetch(url: &HttpUrl, start: u64, end: u64, total: Option<u64>) -> io::Result<Part> {
    fetch_within(url, start, end, total, REQUEST_DEADLINE)
}

/// [`fetch`] with the deadline for the whole request given.
fn fetch_within(url: &HttpUrl, start: u64, end: u64, total: Option<u64>, deadline: Duration) -> io::Result<Part> {
    if end < start {
        return Err(invalid("empty range"));
    }
    let at = Instant::now() + deadline;
    let stream = TcpStream::connect_timeout(&url.addr, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nRange: bytes={start}-{end}\r\nAccept: */*\r\nConnection: close\r\n\r\n",
        url.target, url.host
    );
    io::Write::write_all(&mut &stream, request.as_bytes())?;
    let mut reader = BufReader::new(Deadline { stream, at });
    let resource = read_response_head(&mut reader, start, end, total)?;
    // `read_response_head` checked that the length is the range's and at most `MAX_REQUEST_BYTES`.
    let wanted = end - start + 1;
    let mut body = vec![0; usize::try_from(wanted).map_err(|_| invalid("range does not fit memory"))?];
    reader.read_exact(&mut body)?;
    Ok(Part { body, total: resource })
}

impl HttpReader {
    /// Connects and learns the resource's length with a one-byte range request.
    ///
    /// # Errors
    ///
    /// Any failure of the request or a response that is not the range asked for (a server without range support
    /// answers `200`, which is refused).
    pub fn open(url: &HttpUrl) -> io::Result<Self> {
        let part = fetch(url, 0, 0, None)?;
        Ok(Self {
            url: url.clone(),
            len: part.total,
            pos: 0,
            fetched: 1,
            blocks: vec![(0, part.body)],
        })
    }

    /// The index of the kept block that holds `pos` and the offset of `pos` in it.
    fn find(&self, pos: u64) -> Option<(usize, usize)> {
        self.blocks.iter().enumerate().find_map(|(index, (start, block))| {
            let at = usize::try_from(pos.checked_sub(*start)?).ok()?;
            (at < block.len()).then_some((index, at))
        })
    }

    /// Fetches the block that starts at `self.pos` (at least `min` bytes when the resource has them) and keeps it as
    /// the most recently used, within [`MAX_KEPT_BLOCKS`] and [`MAX_KEPT_BYTES`].
    fn fetch_block(&mut self, min: usize) -> io::Result<()> {
        let wanted = BLOCK_BYTES
            .max(u64::try_from(min).unwrap_or(u64::MAX))
            .min(MAX_REQUEST_BYTES);
        let end = self.len.min(self.pos.saturating_add(wanted)) - 1;
        let budget = self.len.saturating_mul(FETCH_BUDGET_FACTOR).saturating_add(BLOCK_BYTES);
        let size = end - self.pos + 1;
        if self.fetched.saturating_add(size) > budget {
            return Err(invalid("the input was re-read more often than the limit"));
        }
        let part = fetch(&self.url, self.pos, end, Some(self.len))?;
        self.fetched = self.fetched.saturating_add(size);
        self.blocks.push((self.pos, part.body));
        while self.blocks.len() > 1
            && (self.blocks.len() > MAX_KEPT_BLOCKS
                || self.blocks.iter().map(|(_, b)| b.len()).sum::<usize>() > MAX_KEPT_BYTES)
        {
            self.blocks.remove(0);
        }
        Ok(())
    }
}

impl Read for HttpReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        let (index, at) = match self.find(self.pos) {
            Some(found) => found,
            None => {
                self.fetch_block(buf.len())?;
                (self.blocks.len() - 1, 0)
            }
        };
        // The block just used becomes the most recently used.
        if index + 1 != self.blocks.len() {
            let used = self.blocks.remove(index);
            self.blocks.push(used);
        }
        let available = self.blocks.last().and_then(|(_, b)| b.get(at..)).unwrap_or_default();
        let n = available.len().min(buf.len());
        buf.get_mut(..n)
            .ok_or_else(|| invalid("buffer"))?
            .copy_from_slice(available.get(..n).ok_or_else(|| invalid("block"))?);
        self.pos += u64::try_from(n).map_err(|_| invalid("size"))?;
        Ok(n)
    }
}

impl Seek for HttpReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        };
        let target = target.ok_or_else(|| invalid("seek before the start"))?;
        self.pos = target;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(url: &str) -> Option<HttpUrl> {
        parse_loopback_http(url)
    }

    #[test]
    fn loopback_http_urls_are_split_and_others_refused() {
        let url = http("http://127.0.0.1:8096/media/abc?x=1").expect("loopback");
        assert_eq!(url.addr, "127.0.0.1:8096".parse().expect("addr"));
        assert_eq!(url.host, "127.0.0.1:8096");
        assert_eq!(url.target, "/media/abc?x=1");
        assert_eq!(http("http://127.1.2.3/x").expect("127/8").addr.port(), 80);
        assert_eq!(http("http://[::1]:9/x").expect("v6").addr.port(), 9);
        let v6 = http("http://[::1]/x").expect("v6 without a port");
        assert_eq!((v6.addr.port(), v6.host.as_str()), (80, "[::1]"));
        for bad in [
            "http://localhost:80/x",
            "http://10.0.0.1/x",
            "http://192.168.1.2:80/x",
            "http://example.com/x",
            "https://127.0.0.1/x",
            "http://user:pw@127.0.0.1/x",
            "http://127.0.0.1:99999/x",
            "http://127.0.0.1:/x",
            "http://127.0.0.1/x#frag",
            "http://127.0.0.1/x y",
            "http://0.0.0.0/x",
            "http://[::ffff:127.0.0.1]/x",
            // the authority is the `Host` header; nothing but the literal and `:digits` passes.
            "http://[::1]x/y",
            "http://[::1]:/y",
            "http://[::1]:9x/y",
            "http://[127.0.0.1]/y",
            "http://[127.0.0.1]:80/y",
            "http://[::1]\r\nX: y/x",
            "http://[::1]:80\r\nX: y/x",
            "http://127.0.0.1\r\nX: y/x",
            "http://127.0.0.1:80\r\n/x",
            "http://[::1%25lo]/x",
        ] {
            assert_eq!(http(bad), None, "{bad}");
        }
    }

    #[test]
    fn locate_applies_the_whitelist_and_refuses_other_protocols() {
        let tcp_http = Some("http,tcp");
        assert!(matches!(
            locate("http://127.0.0.1:1/a", tcp_http),
            Some(Location::Http(_))
        ));
        // without a whitelist HTTP is FFmpeg's, local files are read.
        assert_eq!(locate("http://127.0.0.1:1/a", None), None);
        assert_eq!(locate("/m/a.mp4", None), Some(Location::File("/m/a.mp4".into())));
        assert_eq!(
            locate("http://127.0.0.1:1/a", Some("")),
            None,
            "the list of a repeated option"
        );
        assert_eq!(locate("http://127.0.0.1:1/a", Some("http")), None, "tcp is needed too");
        assert_eq!(locate("http://127.0.0.1:1/a", Some("file")), None);
        assert_eq!(locate("a.mp4", tcp_http), None, "FFmpeg refuses file: here");
        assert_eq!(locate("file:a.mp4", tcp_http), None);
        assert_eq!(
            locate("a.mp4", Some("file,crypto")),
            Some(Location::File("a.mp4".into()))
        );
        assert_eq!(locate("file:/m/a.mp4", None), Some(Location::File("/m/a.mp4".into())));
        assert_eq!(
            locate("file:///m/a.mp4", None),
            Some(Location::File("///m/a.mp4".into()))
        );
        for bad in [
            "-",
            "concat:a|b",
            "pipe:0",
            "rtsp://127.0.0.1/x",
            "file:http://127.0.0.1/x",
            "file:",
            "tcp://127.0.0.1:1",
        ] {
            assert_eq!(locate(bad, None), None, "{bad}");
        }
        // no other host is ever a location, whatever the whitelist says.
        for host in [
            "10.255.255.1:9",
            "192.168.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "[::]",
            "[fe80::1]",
            "[::ffff:127.0.0.1]",
            "localhost",
            "127.0.0.1.nip.io",
            "2130706433",
            "0x7f000001",
            "127.1",
        ] {
            assert_eq!(locate(&format!("http://{host}/x"), Some("http,tcp")), None, "{host}");
        }
    }

    fn opt(name: &str, value: &str) -> Opt {
        Opt {
            name: name.to_owned(),
            spec: None,
            value: OptValue::Text(value.to_owned()),
        }
    }

    #[test]
    fn targets_are_limited_to_2048_bytes() {
        let at_limit = format!("http://127.0.0.1/{}", "a".repeat(MAX_TARGET_BYTES - 1));
        assert_eq!(http(&at_limit).expect("at the limit").target.len(), MAX_TARGET_BYTES);
        assert_eq!(http(&format!("{at_limit}a")), None, "one byte more");
        assert_eq!(http("http://127.0.0.1/a\u{e9}"), None, "not ASCII");
    }

    #[test]
    fn whitelist_of_a_repeated_option_names_nothing() {
        assert_eq!(
            whitelist(&[opt("y", ""), opt("protocol_whitelist", "http,tcp")]),
            Some("http,tcp")
        );
        assert_eq!(whitelist(&[opt("y", "")]), None);
        let twice = [opt("protocol_whitelist", "file"), opt("protocol_whitelist", "http,tcp")];
        assert_eq!(whitelist(&twice), Some(""));
    }

    /// a listener that drips its answer, a byte before each read would time out, ends at the
    /// request's deadline. The server sends a byte every 20 ms for 10 s; the deadline is 300 ms.
    #[test]
    fn fetch_a_dripping_answer_ends_at_the_request_deadline() {
        use std::io::Write;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("accept");
            for byte in b"HTTP/1.1 206 Partial Content\r\n".iter().cycle().take(500) {
                if socket.write_all(&[*byte]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let url = http(&format!("http://127.0.0.1:{port}/x")).expect("url");
        let started = Instant::now();
        let err = fetch_within(&url, 0, 0, None, Duration::from_millis(300))
            .err()
            .expect("refused");
        let took = started.elapsed();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert!(took < Duration::from_secs(5), "took {took:?}");
        server.join().expect("server");
    }

    #[test]
    fn progress_targets_are_the_two_pipes_and_files() {
        assert_eq!(progress_target("pipe:1"), Some(ProgressTarget::Stdout));
        assert_eq!(progress_target("pipe:2"), Some(ProgressTarget::Stderr));
        assert_eq!(
            progress_target("file:/d/p.txt"),
            Some(ProgressTarget::File("/d/p.txt".into()))
        );
        assert_eq!(progress_target("p.txt"), Some(ProgressTarget::File("p.txt".into())));
        // a `file:` name without a folder is the file in the working folder, as FFmpeg's file protocol opens it.
        assert_eq!(
            progress_target("file:p.txt"),
            Some(ProgressTarget::File("p.txt".into()))
        );
        for bad in ["pipe:0", "pipe:", "-", "http://127.0.0.1:1/p", "file:", "unix:/x"] {
            assert_eq!(progress_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn output_paths_are_plain_or_file_urls() {
        assert_eq!(output_path("index.m3u8").as_deref(), Some("index.m3u8"));
        assert_eq!(output_path("file:/d/main.m3u8").as_deref(), Some("/d/main.m3u8"));
        // Stratos writes `file:ffmpeg.m3u8` in the session folder.
        assert_eq!(output_path("file:main.m3u8").as_deref(), Some("main.m3u8"));
        for bad in ["file:", "http://127.0.0.1/x.m3u8", "pipe:1", "a|b", "file:http://x/y"] {
            assert_eq!(output_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn format_url_for_output_keeps_scheme_host_port_and_path_only() {
        assert_eq!(
            format_url_for_output("http://user:pw123@127.0.0.1:9/x?token=pw123"),
            "http://127.0.0.1:9/x"
        );
    }
}
