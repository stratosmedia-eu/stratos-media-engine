// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The probe exports called as C would: raw pointers, null out-parameters, short buffers, freed and forged
//! handles, a stream through callbacks, and the tiny MP4 fixture against the values of its golden probe subset
//! (`corpus/golden/fixtures-probe/h264_aac.mp4.probe.json`: 0.200000 s, 157160 b/s, h264 64x36 + aac 8000 Hz mono).

use std::ffi::c_void;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::Mutex;

use sme_native::*;

const MP4: &[u8] = include_bytes!("../../sme-media/tests/fixtures/h264_aac.mp4");
const MKV: &[u8] = include_bytes!("../../sme-media/tests/fixtures/h264_aac.mkv");

/// An open probe result, freed on drop.
struct Probe(*mut SmeProbe);

impl Drop for Probe {
    fn drop(&mut self) {
        assert_eq!(sme_probe_free(self.0), SME_OK);
    }
}

fn open_memory(data: &[u8]) -> (i32, *mut SmeProbe, u64) {
    let mut probe = std::ptr::dangling_mut::<SmeProbe>();
    let mut offset = u64::MAX;
    // SAFETY: `data` and both out-parameters are live for the call.
    let status = unsafe { sme_probe_open_memory(data.as_ptr(), data.len(), &raw mut probe, &raw mut offset) };
    (status, probe, offset)
}

fn probe_mp4() -> Probe {
    let (status, probe, offset) = open_memory(MP4);
    assert_eq!((status, offset), (SME_OK, 0));
    Probe(probe)
}

fn format(probe: *const SmeProbe) -> (i32, SmeFormatInfo) {
    let mut info = SmeFormatInfo::default();
    // SAFETY: `info` is a live, aligned out-parameter.
    let status = unsafe { sme_probe_format(probe, &raw mut info) };
    (status, info)
}

fn stream_info(probe: *const SmeProbe, index: u32) -> (i32, SmeStreamInfo) {
    let mut info = SmeStreamInfo::default();
    // SAFETY: `info` is a live, aligned out-parameter.
    let status = unsafe { sme_probe_stream_info(probe, index, &raw mut info) };
    (status, info)
}

fn bytes(probe: *const SmeProbe, index: u32, field: u32, capacity: usize) -> (i32, Vec<u8>, usize) {
    let mut out = vec![0u8; capacity];
    let mut len = usize::MAX;
    // SAFETY: `out` has `capacity` writable bytes; `len` is a live out-parameter.
    let status = unsafe { sme_probe_stream_bytes(probe, index, field, out.as_mut_ptr(), out.len(), &raw mut len) };
    out.truncate(len.min(capacity));
    (status, out, len)
}

fn text(probe: *const SmeProbe, index: u32, field: u32) -> String {
    let (status, out, _) = bytes(probe, index, field, 64);
    assert_eq!(status, SME_OK);
    String::from_utf8(out).expect("UTF-8")
}

fn last_error() -> String {
    let mut out = [0u8; 512];
    let mut len = 0usize;
    // SAFETY: `out` and `len` are live for the call.
    let status = unsafe { sme_last_error(out.as_mut_ptr(), out.len(), &raw mut len) };
    assert_eq!(status, SME_OK);
    String::from_utf8(out[..len].to_vec()).expect("UTF-8")
}

#[test]
fn probe_open_memory_mp4_fixture_reports_the_golden_format() {
    let probe = probe_mp4();
    let (status, info) = format(probe.0);
    assert_eq!(status, SME_OK);
    assert_eq!(info.container, SME_CONTAINER_MP4);
    assert_eq!(info.stream_count, 2);
    assert_eq!(info.flags, SME_FORMAT_HAS_DURATION | SME_FORMAT_HAS_BIT_RATE);
    assert_eq!(info.duration_ms, 200);
    assert_eq!(
        info.duration_ticks * 1000 * info.duration_time_base_num / info.duration_time_base_den,
        200
    );
    assert_eq!(info.bit_rate, 157_160);

    let mut name = [0u8; 64];
    let mut len = 0usize;
    // SAFETY: `name` and `len` are live for the call.
    let status = unsafe { sme_probe_format_name(probe.0, name.as_mut_ptr(), name.len(), &raw mut len) };
    assert_eq!(status, SME_OK);
    assert_eq!(&name[..len], b"mov,mp4,m4a,3gp,3g2,mj2");
}

#[test]
fn probe_stream_info_mp4_fixture_reports_the_golden_streams() {
    let probe = probe_mp4();
    let (status, video) = stream_info(probe.0, 0);
    assert_eq!(status, SME_OK);
    assert_eq!(
        (video.index, video.kind, video.width, video.height),
        (0, SME_STREAM_KIND_VIDEO, 64, 36)
    );
    assert_eq!((video.time_base_num, video.time_base_den), (1, 10240));
    assert_eq!(video.flags, SME_STREAM_HAS_DURATION | SME_STREAM_DEFAULT);
    assert_eq!(video.duration_ms, 200);
    assert_eq!(text(probe.0, 0, SME_STREAM_FIELD_CODEC_NAME), "h264");
    assert_eq!(text(probe.0, 0, SME_STREAM_FIELD_LANGUAGE), "und");

    let (status, audio) = stream_info(probe.0, 1);
    assert_eq!(status, SME_OK);
    assert_eq!(
        (audio.kind, audio.sample_rate, audio.channels, audio.width),
        (SME_STREAM_KIND_AUDIO, 8000, 1, 0)
    );
    assert_eq!((audio.time_base_num, audio.time_base_den), (1, 8000));
    assert_eq!(text(probe.0, 1, SME_STREAM_FIELD_CODEC_NAME), "aac");
    assert_eq!(text(probe.0, 1, SME_STREAM_FIELD_CHANNEL_LAYOUT), "mono");
    // Read from the `esds` / `avcC` boxes since.
    assert_eq!(text(probe.0, 1, SME_STREAM_FIELD_PROFILE), "LC");
    assert_eq!(text(probe.0, 0, SME_STREAM_FIELD_PROFILE), "High");
    // FFmpeg's extradata: the AAC decoder specific info inside `esds` (`extradata_size` 5 in the reference output).
    assert_eq!(bytes(probe.0, 1, SME_STREAM_FIELD_CODEC_PRIVATE, 64).2, 5);
    assert_eq!(bytes(probe.0, 0, SME_STREAM_FIELD_CODEC_PRIVATE, 64).2, 44);
}

#[test]
fn probe_stream_getters_out_of_range_and_unknown_field_are_invalid_argument() {
    let probe = probe_mp4();
    assert_eq!(stream_info(probe.0, 2).0, SME_ERR_INVALID_ARGUMENT);
    assert!(last_error().contains("index out of range"));
    assert_eq!(stream_info(probe.0, u32::MAX).0, SME_ERR_INVALID_ARGUMENT);
    assert_eq!(
        bytes(probe.0, 2, SME_STREAM_FIELD_CODEC_NAME, 8).0,
        SME_ERR_INVALID_ARGUMENT
    );
    assert_eq!(bytes(probe.0, 0, 0, 8).0, SME_ERR_INVALID_ARGUMENT);
    assert_eq!(bytes(probe.0, 0, 99, 8).0, SME_ERR_INVALID_ARGUMENT);
    assert!(last_error().contains("unknown field"));
}

#[test]
fn probe_stream_bytes_short_buffer_reports_the_length_and_writes_nothing() {
    let probe = probe_mp4();
    let (status, out, len) = bytes(probe.0, 0, SME_STREAM_FIELD_CODEC_NAME, 2);
    assert_eq!((status, len), (SME_ERR_BUFFER_TOO_SMALL, 4));
    assert_eq!(out, [0, 0]);
}

#[test]
fn probe_open_memory_truncated_file_is_malformed_with_offset_and_no_handle() {
    let (status, probe, offset) = open_memory(&MP4[..MP4.len() / 2]);
    assert_eq!(status, SME_ERR_MALFORMED);
    assert!(probe.is_null());
    assert!(offset > 0 && offset <= MP4.len() as u64, "offset {offset}");
    assert!(last_error().starts_with("sme_probe_open_memory: malformed at offset"));
}

#[test]
fn probe_open_memory_mpeg_ts_and_unknown_bytes_are_unsupported() {
    for data in [
        b"\x47\x40\x00\x10\0\0\0\0".as_slice(),
        b"RIFF\0\0\0\0AVI LIST".as_slice(),
    ] {
        let (status, probe, offset) = open_memory(data);
        assert_eq!((status, offset), (SME_ERR_UNSUPPORTED, 0));
        assert!(probe.is_null());
    }
    assert!(last_error().contains("unsupported"));
}

#[test]
fn probe_open_memory_truncated_matroska_is_malformed_not_unsupported() {
    let (status, probe, _) = open_memory(&MKV[..10]);
    assert_eq!(status, SME_ERR_MALFORMED);
    assert!(probe.is_null());
}

#[test]
fn probe_open_memory_empty_input_is_malformed_at_zero() {
    let (status, probe, offset) = open_memory(&[]);
    assert_eq!((status, offset), (SME_ERR_MALFORMED, 0));
    assert!(probe.is_null());
}

#[test]
fn probe_open_null_pointers_are_invalid_argument() {
    let mut probe = std::ptr::null_mut();
    let mut offset = 0u64;
    let mut len = 0usize;
    // SAFETY: the null pointers are the cases under test; each must be refused before any read or write.
    unsafe {
        assert_eq!(
            sme_probe_open_memory(std::ptr::null(), 4, &raw mut probe, &raw mut offset),
            SME_ERR_INVALID_ARGUMENT
        );
        assert_eq!(
            sme_probe_open_memory(MP4.as_ptr(), MP4.len(), std::ptr::null_mut(), &raw mut offset),
            SME_ERR_INVALID_ARGUMENT
        );
        assert_eq!(
            sme_probe_open_memory(MP4.as_ptr(), MP4.len(), &raw mut probe, std::ptr::null_mut()),
            SME_ERR_INVALID_ARGUMENT
        );
        assert_eq!(
            sme_probe_open(std::ptr::null(), &raw mut probe, &raw mut offset),
            SME_ERR_INVALID_HANDLE
        );
        assert!(probe.is_null());
        let p = probe_mp4();
        assert_eq!(sme_probe_format(p.0, std::ptr::null_mut()), SME_ERR_INVALID_ARGUMENT);
        assert_eq!(
            sme_probe_stream_info(p.0, 0, std::ptr::null_mut()),
            SME_ERR_INVALID_ARGUMENT
        );
        assert_eq!(
            sme_probe_format_name(p.0, std::ptr::null_mut(), 0, std::ptr::null_mut()),
            SME_ERR_INVALID_ARGUMENT
        );
        assert_eq!(
            sme_probe_stream_bytes(
                p.0,
                0,
                SME_STREAM_FIELD_CODEC_NAME,
                std::ptr::null_mut(),
                8,
                &raw mut len
            ),
            SME_ERR_INVALID_ARGUMENT
        );
    }
}

#[test]
fn probe_free_null_is_ok_twice_and_forged_are_invalid_handle() {
    assert_eq!(sme_probe_free(std::ptr::null_mut()), SME_OK);
    let (status, probe, _) = open_memory(MP4);
    assert_eq!(status, SME_OK);
    assert_eq!(sme_probe_free(probe), SME_OK);
    assert_eq!(sme_probe_free(probe), SME_ERR_INVALID_HANDLE);
    assert_eq!(format(probe).0, SME_ERR_INVALID_HANDLE);
    let forged = std::ptr::without_provenance_mut::<SmeProbe>(0xDEAD_BEEF);
    assert_eq!(sme_probe_free(forged), SME_ERR_INVALID_HANDLE);
    assert_eq!(stream_info(forged, 0).0, SME_ERR_INVALID_HANDLE);
    // A handle of another type is not a probe result.
    let mut context = std::ptr::null_mut();
    // SAFETY: `context` is a live out-parameter.
    let created = unsafe { sme_context_create(&raw mut context) };
    assert_eq!(created, SME_OK);
    assert_eq!(format(context.cast()).0, SME_ERR_INVALID_HANDLE);
    assert_eq!(sme_context_free(context), SME_OK);
}

// --- Through a caller's stream (ABI-02 callbacks) ---

unsafe extern "C" fn read_cb(user_data: *mut c_void, buffer: *mut u8, capacity: usize, out_read: *mut usize) -> i32 {
    // SAFETY: `user_data` is the `Mutex<Cursor>` the test passed, alive until the stream is freed; `buffer` has
    // `capacity` writable bytes and `out_read` is writable for this call (sme.h's read contract).
    unsafe {
        let input = &*user_data.cast::<Mutex<Cursor<Vec<u8>>>>();
        let slice = std::slice::from_raw_parts_mut(buffer, capacity);
        match input.lock().map(|mut cursor| cursor.read(slice)) {
            Ok(Ok(count)) => {
                out_read.write(count);
                SME_OK
            }
            _ => SME_ERR_IO,
        }
    }
}

unsafe extern "C" fn seek_cb(user_data: *mut c_void, offset: u64) -> i32 {
    // SAFETY: as for `read_cb`.
    let input = unsafe { &*user_data.cast::<Mutex<Cursor<Vec<u8>>>>() };
    match input.lock().map(|mut cursor| cursor.seek(SeekFrom::Start(offset))) {
        Ok(Ok(_)) => SME_OK,
        _ => SME_ERR_IO,
    }
}

fn create_stream(input: &Mutex<Cursor<Vec<u8>>>, seekable: bool, length: u64) -> *mut SmeStream {
    let mut stream = std::ptr::null_mut();
    let seek: Option<SmeSeekFn> = if seekable { Some(seek_cb) } else { None };
    let user_data = std::ptr::from_ref(input).cast_mut().cast::<c_void>();
    // SAFETY: the callbacks never unwind; `input` outlives the stream (freed before the test returns).
    let status = unsafe { sme_stream_create(Some(read_cb), seek, user_data, length, &raw mut stream) };
    assert_eq!(status, SME_OK);
    stream
}

fn open_stream(stream: *const SmeStream) -> (i32, *mut SmeProbe, u64) {
    let mut probe = std::ptr::null_mut();
    let mut offset = 0u64;
    // SAFETY: both out-parameters are live for the call.
    let status = unsafe { sme_probe_open(stream, &raw mut probe, &raw mut offset) };
    (status, probe, offset)
}

#[test]
fn probe_open_stream_mp4_fixture_equals_the_memory_probe() {
    let input = Mutex::new(Cursor::new(MP4.to_vec()));
    input.lock().expect("not poisoned").set_position(7);
    let stream = create_stream(&input, true, MP4.len() as u64);
    let (status, probe, _) = open_stream(stream);
    assert_eq!(status, SME_OK);
    let from_stream = Probe(probe);
    let from_memory = probe_mp4();
    assert_eq!(format(from_stream.0), format(from_memory.0));
    assert_eq!(stream_info(from_stream.0, 1), stream_info(from_memory.0, 1));
    // The result owns its data: it stays readable after the stream is gone.
    assert_eq!(sme_stream_free(stream), SME_OK);
    assert_eq!(format(from_stream.0).1.stream_count, 2);
}

#[test]
fn probe_open_stream_without_seek_or_length_is_invalid_argument() {
    let input = Mutex::new(Cursor::new(MP4.to_vec()));
    for (seekable, length) in [(false, MP4.len() as u64), (true, SME_LENGTH_UNKNOWN)] {
        let stream = create_stream(&input, seekable, length);
        let (status, probe, _) = open_stream(stream);
        assert_eq!(status, SME_ERR_INVALID_ARGUMENT);
        assert!(probe.is_null());
        assert_eq!(sme_stream_free(stream), SME_OK);
    }
}

#[test]
fn probe_open_cancelled_stream_is_cancelled() {
    let input = Mutex::new(Cursor::new(MP4.to_vec()));
    let stream = create_stream(&input, true, MP4.len() as u64);
    assert_eq!(sme_stream_cancel(stream), SME_OK);
    let (status, probe, _) = open_stream(stream);
    assert_eq!(status, SME_ERR_CANCELLED);
    assert!(probe.is_null());
    assert_eq!(sme_stream_free(stream), SME_OK);
}

#[test]
fn probe_open_stream_shorter_than_its_length_is_malformed() {
    // 1000 bytes more claimed than there are: the box walk reads a header after the last box that is not there.
    let input = Mutex::new(Cursor::new(MP4.to_vec()));
    let stream = create_stream(&input, true, MP4.len() as u64 + 1000);
    let (status, probe, _) = open_stream(stream);
    assert_eq!(status, SME_ERR_MALFORMED);
    assert!(probe.is_null());
    assert_eq!(sme_stream_free(stream), SME_OK);
}

#[test]
fn probe_stream_flags_and_language_of_the_multi_track_matroska_fixture() {
    // mkv_multi.mkv (K05) has an English and a French audio track and a forced subtitle track
    // (`corpus/golden/fixtures-ffprobe/mkv_multi.mkv.json`); the video track has no language tag.
    let data = include_bytes!("../../sme-media/tests/fixtures/mkv_multi.mkv");
    let (status, probe, _) = open_memory(data);
    assert_eq!(status, SME_OK);
    let probe = Probe(probe);
    assert_eq!(text(probe.0, 0, SME_STREAM_FIELD_LANGUAGE), "");
    assert_eq!(text(probe.0, 1, SME_STREAM_FIELD_LANGUAGE), "eng");
    assert_eq!(text(probe.0, 2, SME_STREAM_FIELD_LANGUAGE), "fra");
    let (status, subtitle) = stream_info(probe.0, 3);
    assert_eq!(status, SME_OK);
    assert_eq!(subtitle.kind, SME_STREAM_KIND_SUBTITLE);
    assert_ne!(subtitle.flags & SME_STREAM_FORCED, 0);
    assert_eq!(
        subtitle.flags & (SME_STREAM_HEARING_IMPAIRED | SME_STREAM_DUB | SME_STREAM_ATTACHED_PIC),
        0
    );
}
