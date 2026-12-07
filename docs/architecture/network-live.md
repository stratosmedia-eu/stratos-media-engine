<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Network and live input

**Status: served** for one case: HTTP input from a loopback IP literal, read with `Range` requests. Everything else
on this page is **planned** (step 5) and goes to the fallback today.

How `sme` reads inputs that are URLs, and how live TV and cameras will reach it. Sources: E-12 ("network protocols
are part of it too"), E-26, Stratos D-25; code in `crates/sme-cli/src/input.rs`; rows in
[COVERAGE "Network protocols and live"](../COVERAGE.md#network-protocols-and-live-e-12-livemd).

## The rule — in force

**`sme` opens a URL only when the command line names it.** Nothing on its own: no update check, no telemetry, no
download at run time. A path or URL found inside a media file (a playlist entry, an external subtitle, a `.strm`) is
data. `sme` follows it only where FFmpeg would follow it for that same command (E-12), and never otherwise.

## Loopback input — Served

- An `http://` input whose host is a loopback IP literal (`127.0.0.0/8` or `::1`, never a name), with
  `-protocol_whitelist http,tcp`. Stratos hands files to `sme` this way.
- The only request is a **range read**: `GET` with `Range`, answered `206` with a matching `Content-Range`.
- A host name, a redirect, or a `200` answer to a range request sends the command to the fallback.
- Served on the probe, the direct-stream lines and the subtitle lines. The response-header reader is a fuzz target.

## The target — Planned

```mermaid
flowchart LR
    url["URL on the command line"] --> proto["Protocol layer (ported from FFmpeg's C)<br/>HTTP/HTTPS, UDP/RTP, RTSP, RTMP, SRT"]
    proto --> tls["TLS: rustls"]
    proto --> demux["Demuxers: MPEG-TS, HLS input, RTP payloads"]
    demux --> core["Remux or transcode"]
    core --> live["Live HLS output:<br/>sliding window, delete_segments"]
```

| Card | What | Depends on |
|---|---|---|
| LIVE-06 | No secrets in output: the rule below, in code, before any remote URL is opened | nothing |
| LIVE-01 | HTTP/HTTPS input from any host: redirects, `-reconnect*`, timeouts, `-user_agent`, `-headers`; M3U tuners, HDHomeRun | rustls after a licence check |
| LIVE-02 | MPEG-TS over UDP/RTP (multicast IPTV): `-fifo_size`, `-timeout`, `-overrun_nonfatal` | the MPEG-TS reader and stream analysis |
| LIVE-03 | RTSP/RTSPS for IP cameras: TCP and UDP transport, Digest and Basic auth, H.264, H.265, AAC, G.711 payloads | LIVE-02 |
| LIVE-04 | Live HLS output: sliding window, `delete_segments`, `append_list`, event playlists, low-latency fMP4 | LIVE-01 |
| LIVE-05 | MJPEG over HTTP, RTMP and SRT inputs | LIVE-01 |

Design rules already decided:

- **Ported, C only** (E-09, E-12): the protocol code comes from FFmpeg's `libavformat` (`http.c`, `udp.c`, `rtsp*.c`,
  `rtmp*.c`, …) with provenance.
- **TLS is rustls**, under its MIT or ISC licence, in place of OpenSSL or GnuTLS (E-12). It would be the first runtime
  dependency of the core; it needs its task and licence check (E-01).
- **Network bytes are hostile**, like file bytes ([security](security.md)): limits, timeouts, no unbounded work.
- **Not in `sme`:** finding cameras (ONVIF) and storing credentials. Stratos owns both and passes `sme` a URL.
- **Tests** use recorded captures and a local test server, never the public network (LIVE.md).

## What live input needs first

Live TV is MPEG-TS. The TS packet reader is built and not served, because MPEG-TS needs **stream analysis**
([probe and containers](probe-containers.md)). So the path to the first served live stream runs through that
step.

**The order (E-26):** after the MPEG-TS step, LIVE-01 (HTTP and HTTPS with rustls), LIVE-04 (live HLS output), LIVE-02
(UDP and RTP). RTSP cameras (LIVE-03) and LIVE-05 when Stratos schedules cameras.

## No secrets in output — decided (E-26), planned in code (LIVE-06)

A URL on the command line can carry a password (`rtsp://user:pass@…`) or a token in its query. **`sme` never writes a
URL's user information or query to stderr, logs or `SME_REPORT`.** The report already writes no paths or URLs; card
LIVE-06 makes the rule hold for every message before the first remote URL is opened.

## Later

- Live TV **recording** to `.ts` and stdin control are command families ([command line](cli-routing-fallback.md)).
- libsrt: called or ported after a licence check (LIVE-05).
