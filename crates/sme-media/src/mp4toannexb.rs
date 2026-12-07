// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Benoit Fouet <benoit.fouet@free.fr>
// Copyright (c) 2015 Anton Khirnov
// Copyright (c) Stratos Contributors. Modified: both bitstream filters ported to Rust (TS-05), 2026-11-20.
// Derived from: ffmpeg/libavcodec/bsf/h264_mp4toannexb.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/bsf/hevc_mp4toannexb.c @ 1041abdc962f

//! Length-prefixed H.264 and HEVC samples (MP4, Matroska) to an Annex B byte stream, with the parameter sets of the
//! decoder configuration record put in front of key frames: the `h264_mp4toannexb` and `hevc_mp4toannexb` bitstream
//! filters, which the MPEG-TS muxer inserts for such input (or the command names with `-bsf:v`, TS-05).
//!
//! - [`H264ToAnnexB`]: the `avcC` record's SPS and PPS become the out-of-band parameter sets; parameter sets found in
//!   the stream replace them (`h264_mp4toannexb_filter_ps`). They are put in front of the first IDR slice of an IDR
//!   picture that has none of its own, a PPS gets the SPS in front when the picture has no SPS, a buffering-period SEI
//!   gets both, exactly as the C filter decides it. Start codes are four bytes for the first unit of a packet and for
//!   in-band parameter sets, three otherwise.
//! - [`HevcToAnnexB`]: the `hvcC` arrays (VPS, SPS, PPS, SEI) become one Annex B block, put in front of the first IRAP
//!   unit of a packet (or of its first parameter set, when the packet carries both); every unit gets a four-byte start
//!   code.
//!
//! Every length from the packet is checked against what remains; a malformed packet is an error with the offset (the
//! reference's filter fails the packet the same way), never a panic.

use crate::malformed::Malformed;

/// The four-byte Annex B start code.
const START_CODE: [u8; 4] = [0, 0, 0, 1];
/// H.264 NAL unit types the filter looks at.
const H264_NAL_SLICE: u8 = 1;
const H264_NAL_IDR_SLICE: u8 = 5;
const H264_NAL_SEI: u8 = 6;
const H264_NAL_SPS: u8 = 7;
const H264_NAL_PPS: u8 = 8;
/// `SEI_TYPE_BUFFERING_PERIOD`.
const SEI_TYPE_BUFFERING_PERIOD: u8 = 0;
/// HEVC NAL unit types (`hevc.h`).
const HEVC_NAL_BLA_W_LP: u8 = 16;
const HEVC_NAL_RSV_IRAP_VCL23: u8 = 23;
const HEVC_NAL_VPS: u8 = 32;
const HEVC_NAL_PPS: u8 = 34;
const HEVC_NAL_SEI_PREFIX: u8 = 39;
const HEVC_NAL_SEI_SUFFIX: u8 = 40;
/// `MIN_HEVCC_LENGTH`: a shorter `hvcC` is taken as Annex B already.
const MIN_HEVCC_LENGTH: usize = 23;
/// The largest packet the filters take (`INT_MAX` in the C code, here a limit on what one access unit may hold;
/// security.md): 64 MiB, far above any real coded picture.
pub const MAX_PACKET_BYTES: usize = 64 << 20;

/// Whether a decoder configuration record is Annex B already (`AV_RB24 == 1` or `AV_RB32 == 1`): the filters then
/// pass packets through unchanged.
fn looks_annex_b(extradata: &[u8]) -> bool {
    extradata.get(..3) == Some(&[0, 0, 1]) || extradata.get(..4) == Some(&START_CODE)
}

/// Reads `bytes` big-endian bytes at `at`; bytes past the end read as zero (the C code reads its zero padding there).
fn read_be_padded(data: &[u8], at: usize, bytes: usize) -> u32 {
    (0..bytes).fold(0u32, |acc, i| {
        let byte = at.checked_add(i).and_then(|p| data.get(p)).copied().unwrap_or(0);
        (acc << 8) | u32::from(byte)
    })
}

fn malformed(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}

/// Where an inserted or copied unit's start code comes from (`enum PsSource`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum PsSource {
    /// Out-of-band parameter sets carry their own start codes.
    OutOfBand,
    /// A unit that is not a parameter set.
    None,
    /// A parameter set found in the packet.
    InBand,
}

/// `count_or_copy`: appends `unit` with the start code its source asks for.
fn count_or_copy(out: &mut Vec<u8>, unit: &[u8], ps: PsSource) {
    match ps {
        PsSource::OutOfBand => {}
        PsSource::InBand => out.extend_from_slice(&START_CODE),
        PsSource::None if out.is_empty() => out.extend_from_slice(&START_CODE),
        PsSource::None => out.extend_from_slice(&[0, 0, 1]),
    }
    out.extend_from_slice(unit);
}

/// The NAL units of a length-prefixed packet, each as `(offset of the unit, unit)`; zero-length units are skipped as
/// the C loop's `continue` skips them. Fails at the first length that runs past the packet.
fn units(data: &[u8], length_size: usize) -> Result<Vec<(usize, &[u8])>, Malformed> {
    let mut out = Vec::new();
    let mut at = 0usize;
    loop {
        if data.len().saturating_sub(at) < length_size {
            return Err(malformed(at, "NAL unit length runs past the packet"));
        }
        let size = read_be_padded(data, at, length_size);
        at += length_size;
        let size = usize::try_from(size).map_err(|_| malformed(at, "NAL unit length too large"))?;
        let end = at
            .checked_add(size)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| malformed(at, "NAL unit runs past the packet"))?;
        if size != 0 {
            let unit = data
                .get(at..end)
                .ok_or_else(|| malformed(at, "NAL unit runs past the packet"))?;
            out.push((at, unit));
        }
        at = end;
        if at >= data.len() {
            return Ok(out);
        }
    }
}

/// `h264_mp4toannexb`: state between packets of one stream.
#[derive(Debug, Clone)]
pub struct H264ToAnnexB {
    sps: Vec<u8>,
    pps: Vec<u8>,
    length_size: usize,
    new_idr: bool,
    idr_sps_seen: bool,
    idr_pps_seen: bool,
    extradata: Vec<u8>,
}

impl H264ToAnnexB {
    /// The filter for a stream with the `avcC` record `avcc` (`h264_mp4toannexb_init`); `Ok(None)` when the record is
    /// empty or Annex B already (the filter then passes packets through).
    ///
    /// # Errors
    /// A record shorter than 7 bytes, or one whose parameter sets run past its end.
    pub fn new(avcc: &[u8]) -> Result<Option<Self>, Malformed> {
        if avcc.is_empty() || looks_annex_b(avcc) {
            return Ok(None);
        }
        if avcc.len() < 7 {
            return Err(malformed(0, "avcC shorter than 7 bytes"));
        }
        // h264_extradata_to_annexb. The C code reads with unchecked readers over a zero-padded buffer; a position may
        // run past the end (reads give zero there), and the check below then fails because nothing is left.
        let length_size = usize::from((avcc.get(4).copied().unwrap_or(0) & 0x3) + 1);
        let mut at = 5usize;
        let mut unit_nb = read_be_padded(avcc, at, 1) & 0x1f;
        at += 1;
        let mut out = Vec::new();
        let mut sps_done = false;
        let mut pps_offset = 0usize;
        if unit_nb == 0 {
            unit_nb = read_be_padded(avcc, at, 1);
            at += 1;
            sps_done = true;
        }
        while unit_nb > 0 {
            unit_nb -= 1;
            let unit_size = usize::try_from(read_be_padded(avcc, at, 2)).unwrap_or(usize::MAX);
            at += 2;
            let left = avcc.len().checked_sub(at);
            if left.is_none_or(|left| left < unit_size + usize::from(!sps_done)) {
                return Err(malformed(at, "avcC parameter sets truncated"));
            }
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(avcc.get(at..at + unit_size).unwrap_or_default());
            at += unit_size;
            if unit_nb == 0 && !sps_done {
                sps_done = true;
                unit_nb = read_be_padded(avcc, at, 1);
                at += 1;
                pps_offset = out.len();
            }
        }
        let (sps, pps) = out.split_at(pps_offset.min(out.len()));
        Ok(Some(Self {
            sps: sps.to_vec(),
            pps: pps.to_vec(),
            length_size,
            new_idr: true,
            idr_sps_seen: false,
            idr_pps_seen: false,
            extradata: out,
        }))
    }

    /// The stream's extradata after the filter (`par_out->extradata`): the record's parameter sets in Annex B.
    #[must_use]
    pub fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    /// `h264_mp4toannexb_filter_ps`: parameter sets found in the packet replace the stored ones (the first of a kind
    /// replaces, later ones of the same packet are appended).
    fn filter_ps(&mut self, units: &[(usize, &[u8])]) {
        let (mut sps_count, mut pps_count) = (0usize, 0usize);
        for (_, unit) in units {
            let (store, count) = match unit.first().map(|b| b & 0x1f) {
                Some(H264_NAL_SPS) => (&mut self.sps, &mut sps_count),
                Some(H264_NAL_PPS) => (&mut self.pps, &mut pps_count),
                _ => continue,
            };
            if *count == 0 {
                store.clear();
            }
            store.extend_from_slice(&START_CODE);
            store.extend_from_slice(unit);
            *count += 1;
        }
    }

    /// Filters one packet.
    ///
    /// # Errors
    /// A NAL unit length that runs past the packet, or a packet above [`MAX_PACKET_BYTES`]; the state is unchanged.
    pub fn filter(&mut self, data: &[u8]) -> Result<Vec<u8>, Malformed> {
        if data.len() > MAX_PACKET_BYTES {
            return Err(malformed(0, "video packet above the limit"));
        }
        let units = units(data, self.length_size)?;
        self.filter_ps(&units);
        let (mut new_idr, mut sps_seen, mut pps_seen) = (self.new_idr, self.idr_sps_seen, self.idr_pps_seen);
        let mut out = Vec::with_capacity(data.len() + self.sps.len() + self.pps.len());
        for &(at, unit) in &units {
            let unit_type = unit.first().map_or(0, |b| b & 0x1f);
            // The byte after the NAL header; the C code reads it even for a one-byte unit (the packet's next byte or
            // its padding).
            let second = data.get(at + 1).copied().unwrap_or(0);
            if unit_type == H264_NAL_SPS {
                sps_seen = true;
                new_idr = true;
            } else if unit_type == H264_NAL_PPS {
                pps_seen = true;
                new_idr = true;
                if !sps_seen && !self.sps.is_empty() {
                    count_or_copy(&mut out, &self.sps, PsSource::OutOfBand);
                    sps_seen = true;
                }
            }
            if !new_idr && unit_type == H264_NAL_IDR_SLICE && second & 0x80 != 0 {
                new_idr = true;
            }
            if unit_type == H264_NAL_SEI && second == SEI_TYPE_BUFFERING_PERIOD && !sps_seen && !pps_seen {
                if !self.sps.is_empty() {
                    count_or_copy(&mut out, &self.sps, PsSource::OutOfBand);
                    sps_seen = true;
                }
                if !self.pps.is_empty() {
                    count_or_copy(&mut out, &self.pps, PsSource::OutOfBand);
                    pps_seen = true;
                }
            }
            if new_idr && unit_type == H264_NAL_IDR_SLICE && !sps_seen && !pps_seen {
                if !self.sps.is_empty() {
                    count_or_copy(&mut out, &self.sps, PsSource::OutOfBand);
                }
                if !self.pps.is_empty() {
                    count_or_copy(&mut out, &self.pps, PsSource::OutOfBand);
                }
                new_idr = false;
            } else if new_idr && unit_type == H264_NAL_IDR_SLICE && sps_seen && !pps_seen && !self.pps.is_empty() {
                count_or_copy(&mut out, &self.pps, PsSource::OutOfBand);
            }
            let ps = if matches!(unit_type, H264_NAL_SPS | H264_NAL_PPS) {
                PsSource::InBand
            } else {
                PsSource::None
            };
            count_or_copy(&mut out, unit, ps);
            if unit_type == H264_NAL_SLICE {
                new_idr = true;
                sps_seen = false;
                pps_seen = false;
            }
        }
        self.new_idr = new_idr;
        self.idr_sps_seen = sps_seen;
        self.idr_pps_seen = pps_seen;
        Ok(out)
    }
}

/// `hevc_mp4toannexb`: the record's parameter sets and the NAL length size.
#[derive(Debug, Clone)]
pub struct HevcToAnnexB {
    length_size: usize,
    extradata: Vec<u8>,
}

/// A checked big-endian reader that gives zero past the end, as `bytestream2_get_*` does.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bytes<'_> {
    fn left(&self) -> usize {
        self.data.len().saturating_sub(self.at)
    }

    fn take(&mut self, n: usize) -> u32 {
        if self.left() < n {
            self.at = self.data.len();
            return 0;
        }
        let value = read_be_padded(self.data, self.at, n);
        self.at += n;
        value
    }

    fn skip(&mut self, n: usize) {
        self.at = self.at.saturating_add(n).min(self.data.len());
    }
}

impl HevcToAnnexB {
    /// The filter for a stream with the `hvcC` record `hvcc` (`hevc_mp4toannexb_init`); `Ok(None)` when the record is
    /// shorter than 23 bytes or Annex B already (packets pass through).
    ///
    /// # Errors
    /// An array of a NAL type other than VPS, SPS, PPS or SEI, an empty unit, or a unit that runs past the record.
    pub fn new(hvcc: &[u8]) -> Result<Option<Self>, Malformed> {
        if hvcc.len() < MIN_HEVCC_LENGTH || looks_annex_b(hvcc) {
            return Ok(None);
        }
        let mut b = Bytes { data: hvcc, at: 0 };
        b.skip(21);
        let length_size = usize::try_from((b.take(1) & 3) + 1).unwrap_or(4);
        let num_arrays = b.take(1);
        let mut extradata = Vec::new();
        for _ in 0..num_arrays {
            let nal_type = u8::try_from(b.take(1) & 0x3f).unwrap_or(0);
            let count = b.take(2);
            if !matches!(
                nal_type,
                HEVC_NAL_VPS..=HEVC_NAL_PPS | HEVC_NAL_SEI_PREFIX | HEVC_NAL_SEI_SUFFIX
            ) {
                return Err(malformed(b.at, "hvcC array of a NAL type that is not a parameter set"));
            }
            for _ in 0..count {
                let len = usize::try_from(b.take(2)).unwrap_or(usize::MAX);
                if len == 0 || len > b.left() {
                    return Err(malformed(b.at, "hvcC parameter set truncated"));
                }
                extradata.extend_from_slice(&START_CODE);
                extradata.extend_from_slice(hvcc.get(b.at..b.at + len).unwrap_or_default());
                b.skip(len);
            }
        }
        Ok(Some(Self { length_size, extradata }))
    }

    /// The stream's extradata after the filter: the record's units in Annex B.
    #[must_use]
    pub fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    /// The units of a packet with the C filter's checks (a length below 2 or past the end fails).
    fn units<'a>(&self, data: &'a [u8]) -> Result<Vec<(u8, &'a [u8])>, Malformed> {
        let mut b = Bytes { data, at: 0 };
        let mut out = Vec::new();
        while b.left() > 0 {
            if b.left() < self.length_size {
                return Err(malformed(b.at, "NAL unit length runs past the packet"));
            }
            let size = usize::try_from(b.take(self.length_size)).unwrap_or(usize::MAX);
            if size < 2 || size > b.left() {
                return Err(malformed(b.at, "NAL unit runs past the packet"));
            }
            let unit = data.get(b.at..b.at + size).unwrap_or_default();
            let nal_type = unit.first().map_or(0, |byte| (byte >> 1) & 0x3f);
            out.push((nal_type, unit));
            b.skip(size);
        }
        Ok(out)
    }

    /// Filters one packet.
    ///
    /// # Errors
    /// A NAL unit length below 2 or past the packet, or a packet above [`MAX_PACKET_BYTES`].
    pub fn filter(&self, data: &[u8]) -> Result<Vec<u8>, Malformed> {
        if data.len() > MAX_PACKET_BYTES {
            return Err(malformed(0, "video packet above the limit"));
        }
        let units = self.units(data)?;
        let is_irap = |t: u8| (HEVC_NAL_BLA_W_LP..=HEVC_NAL_RSV_IRAP_VCL23).contains(&t);
        let is_ps = |t: u8| (HEVC_NAL_VPS..=HEVC_NAL_PPS).contains(&t);
        // The first pass stops after the first IRAP unit: parameter sets after it do not count.
        let mut got_irap = false;
        let mut got_ps = false;
        for &(nal_type, _) in &units {
            if got_irap {
                break;
            }
            got_irap |= is_irap(nal_type);
            got_ps |= is_ps(nal_type);
        }
        let seen_irap_ps = got_irap && got_ps;
        let (mut got_irap, mut got_ps) = (false, false);
        let mut out = Vec::with_capacity(data.len() + self.extradata.len() + 4 * units.len());
        for &(nal_type, unit) in &units {
            let irap = is_irap(nal_type);
            let ps = is_ps(nal_type) && seen_irap_ps;
            if (ps || irap) && !got_ps && !got_irap {
                out.extend_from_slice(&self.extradata);
            }
            got_irap |= irap;
            got_ps |= ps;
            out.extend_from_slice(&START_CODE);
            out.extend_from_slice(unit);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `avcC` with one SPS (`67 64`) and one PPS (`68 ee`), four-byte lengths.
    const AVCC: [u8; 15] = [1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 2, 0x67, 0x64, 1, 0, 2, 0x68, 0xee];

    fn sample(units: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in units {
            out.extend_from_slice(&u32::try_from(unit.len()).unwrap_or(0).to_be_bytes());
            out.extend_from_slice(unit);
        }
        out
    }

    #[test]
    fn h264_record_becomes_annex_b_parameter_sets() {
        let filter = H264ToAnnexB::new(&AVCC).ok().flatten().expect("filter");
        assert_eq!(filter.extradata(), &[0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xee]);
        assert!(H264ToAnnexB::new(&[0, 0, 0, 1, 0x67]).ok().flatten().is_none());
        assert!(H264ToAnnexB::new(&[1, 2, 3]).is_err());
        // A truncated SPS.
        assert!(H264ToAnnexB::new(&[1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 9, 0x67]).is_err());
    }

    #[test]
    fn h264_idr_gets_the_parameter_sets_and_a_slice_does_not() {
        let mut filter = H264ToAnnexB::new(&AVCC).ok().flatten().expect("filter");
        let idr = filter.filter(&sample(&[&[6, 5, 1], &[0x65, 0x88]])).expect("idr");
        assert_eq!(
            idr,
            [
                0, 0, 0, 1, 6, 5, 1, 0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0xee, 0, 0, 1, 0x65, 0x88
            ]
        );
        let slice = filter.filter(&sample(&[&[0x41, 0x9a]])).expect("slice");
        assert_eq!(slice, [0, 0, 0, 1, 0x41, 0x9a]);
        // In-band parameter sets are kept and replace the record's.
        let own = filter
            .filter(&sample(&[&[0x67, 1], &[0x68, 2], &[0x65, 0x88]]))
            .expect("own");
        assert_eq!(own, [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 0x88]);
        assert_eq!(filter.sps, [0, 0, 0, 1, 0x67, 1]);
    }

    #[test]
    fn h264_malformed_lengths_fail_without_panicking() {
        let mut filter = H264ToAnnexB::new(&AVCC).ok().flatten().expect("filter");
        assert!(filter.filter(&[0, 0, 0, 9, 0x65]).is_err());
        assert!(filter.filter(&[0, 0]).is_err());
        assert!(filter.filter(&[]).is_err());
    }

    #[test]
    fn hevc_irap_gets_the_record_in_front() {
        let mut hvcc = vec![1u8; 21];
        hvcc.extend_from_slice(&[0xff, 2, 0xa0, 0, 1, 0, 2, 0x40, 1, 0xa1, 0, 1, 0, 2, 0x42, 1]);
        let filter = HevcToAnnexB::new(&hvcc).ok().flatten().expect("filter");
        assert_eq!(filter.extradata(), &[0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1]);
        let idr = filter.filter(&sample(&[&[0x4e, 1, 5], &[0x26, 1, 7]])).expect("idr");
        assert_eq!(
            idr,
            [
                0, 0, 0, 1, 0x4e, 1, 5, 0, 0, 0, 1, 0x40, 1, 0, 0, 0, 1, 0x42, 1, 0, 0, 0, 1, 0x26, 1, 7
            ]
        );
        let trail = filter.filter(&sample(&[&[0x02, 1, 9]])).expect("trail");
        assert_eq!(trail, [0, 0, 0, 1, 2, 1, 9]);
        assert!(filter.filter(&sample(&[&[0x26]])).is_err());
        let mut bad = hvcc.clone();
        bad[23] = 0x81; // an array of slice units
        assert!(HevcToAnnexB::new(&bad).is_err());
    }
}
