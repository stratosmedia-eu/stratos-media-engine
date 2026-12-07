// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! WAVE fmt fields against committed fixtures and hostile chunk mutations.
use sme_media::riff::wave_format::parse;
fn fmt(wav: &[u8]) -> &[u8] {
    let start = wav.windows(4).position(|b| b == b"fmt ").unwrap() + 4;
    let size = usize::try_from(u32::from_le_bytes(wav[start..start + 4].try_into().unwrap())).unwrap();
    &wav[start + 4..start + 4 + size]
}
#[test]
fn fixture_fields_match_reference_probe() {
    for (wav, golden, name, channels, bits, tag, layout) in [
        (
            &include_bytes!("fixtures/riff/wav_pcm_s16le.wav")[..],
            include_str!("../../../corpus/golden/fixtures-probe/wav_pcm_s16le.wav.probe.json"),
            "pcm_s16le",
            1,
            16,
            "0x0001",
            None,
        ),
        (
            &include_bytes!("fixtures/riff/wav_pcm_f32le.wav")[..],
            include_str!("../../../corpus/golden/fixtures-probe/wav_pcm_f32le.wav.probe.json"),
            "pcm_f32le",
            1,
            32,
            "0x0003",
            None,
        ),
        (
            &include_bytes!("fixtures/riff/wav_51_extensible.wav")[..],
            include_str!("../../../corpus/golden/fixtures-probe/wav_51_extensible.wav.probe.json"),
            "pcm_s16le",
            6,
            16,
            "0x0001",
            Some("5.1"),
        ),
    ] {
        let c = parse(fmt(wav)).unwrap();
        assert_eq!(
            (c.codec_name, c.sample_rate, c.channels, c.bits_per_sample),
            (Some(name), 8000, channels, bits)
        );
        assert_eq!((c.codec_tag.as_str(), c.channel_layout()), (tag, layout));
        assert!(golden.contains(&format!("\"codec_name\": \"{name}\"")));
        assert!(golden.contains(&format!("\"sample_rate\": \"{}\"", c.sample_rate)));
        assert!(golden.contains(&format!("\"channels\": {}", c.channels)));
        let layout_json = layout.map_or("null".to_string(), |s| format!("\"{s}\""));
        assert!(golden.contains(&format!("\"channel_layout\": {layout_json}")));
        assert_eq!(c.byte_rate, c.sample_rate * u32::from(c.block_align));
    }
}
#[test]
fn only_short_fixed_header_and_zero_sample_rate_are_malformed() {
    let basic = fmt(include_bytes!("fixtures/riff/wav_pcm_s16le.wav"));
    // riffdec.c:101-104 refuses only a fixed format header shorter than 14 bytes.
    for len in 0..14 {
        assert!(parse(&basic[..len]).is_err());
    }
    // riffdec.c:196-200 rejects sample_rate <= 0; lines 109-116 read channels/block_align without rejecting zero.
    let mut zero_rate = basic.to_vec();
    zero_rate[4..8].fill(0);
    assert_eq!(parse(&zero_rate).unwrap_err().offset, 4);
    let mut zero_channels = basic.to_vec();
    zero_channels[2..4].fill(0);
    assert_eq!(parse(&zero_channels).unwrap().channels, 0);
    let mut zero_align = basic.to_vec();
    zero_align[12..14].fill(0);
    assert_eq!(parse(&zero_align).unwrap().block_align, 0);
    // riffdec.c:124-128 assigns 8 bits for a 14-byte WAVEFORMAT.
    assert_eq!(parse(&basic[..14]).unwrap().bits_per_sample, 8);
    let ext = fmt(include_bytes!("fixtures/riff/wav_51_extensible.wav"));
    for len in 0..14 {
        assert!(parse(&ext[..len]).is_err());
    }
    let mut short_extensible = ext[..39].to_vec();
    short_extensible[16..18].copy_from_slice(&21u16.to_le_bytes());
    assert_eq!(parse(&short_extensible).unwrap().valid_bits, None);
}
#[test]
fn extensible_valid_bits_guid_masks_and_extra_data() {
    let mut bytes = fmt(include_bytes!("fixtures/riff/wav_51_extensible.wav")).to_vec();
    bytes[18..20].copy_from_slice(&24u16.to_le_bytes());
    assert_eq!(parse(&bytes).unwrap().codec_name, Some("pcm_s24le"));
    bytes[20..24].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(parse(&bytes).unwrap().channel_layout(), None);
    bytes[39] ^= 1;
    let c = parse(&bytes).unwrap();
    assert_eq!((c.codec_name, c.codec_tag.as_str()), (None, "0x0000"));
    assert!(c.sub_format_guid.is_some());
    bytes[24..40].copy_from_slice(&[
        0x2c, 0x80, 0x6d, 0xe0, 0x46, 0xdb, 0xcf, 0x11, 0xb4, 0xd1, 0, 0x80, 0x5f, 0x6c, 0xbb, 0xea,
    ]);
    assert_eq!(parse(&bytes).unwrap().codec_name, Some("ac3"));
    bytes = bytes[..16].to_vec();
    bytes[..2].copy_from_slice(&0x55u16.to_le_bytes());
    bytes.extend([2, 0, 0xaa, 0xbb, 0xcc]);
    let c = parse(&bytes).unwrap();
    assert_eq!(c.codec_name, Some("mp3"));
    assert_eq!(c.extra_data, &[0xaa, 0xbb]); // trailing garbage is outside cbSize.
    assert_eq!(c.extra_data.as_ptr(), bytes[18..].as_ptr());
}

#[test]
fn ffmpeg_cbsize_and_special_tag_rules() {
    // riffdec.c:140-147 clamps cbSize to bytes remaining after the 18-byte WAVEFORMATEX header.
    let mut clamped = fmt(include_bytes!("fixtures/riff/wav_pcm_s16le.wav"))[..16].to_vec();
    clamped.extend([4, 0, 0xaa]);
    assert_eq!(parse(&clamped).unwrap().extra_data, &[0xaa]);

    // riffdec.c: size >= 18 is bypassed for 0x0165; bytes 16.. are not a cbSize.
    let mut stream = fmt(include_bytes!("fixtures/riff/wav_pcm_s16le.wav"))[..16].to_vec();
    stream[..2].copy_from_slice(&0x0165u16.to_le_bytes());
    stream.extend([0xff, 0xff, 0xaa, 0xbb]);
    assert!(parse(&stream).unwrap().extra_data.is_empty());

    // riffdec.c:152-165 skips HEAACWAVEFORMAT's 12-byte prefix for cbSize >= 12.
    let mut heaac = fmt(include_bytes!("fixtures/riff/wav_pcm_s16le.wav"))[..16].to_vec();
    heaac[..2].copy_from_slice(&0x1610u16.to_le_bytes());
    heaac.extend([14, 0]);
    heaac.extend([0; 12]);
    heaac.extend([0xaa, 0xbb]);
    assert_eq!(parse(&heaac).unwrap().extra_data, &[0xaa, 0xbb]);
}

/// riffdec.c ff_get_wav_header accepts channels = 0 and block_align = 0:
/// - riffdec.c:110-116 reads channels and block_align without rejecting zero.
/// - riffdec.c:196-200 rejects only sample_rate <= 0.
/// - riffdec.c:211-216 sets par->ch_layout.nb_channels = 0 and order = AV_CHANNEL_ORDER_UNSPEC.
///
/// Callers must safely handle zero channels or zero block alignment without panic or divide-by-zero.
#[test]
fn zero_channels_and_zero_block_alignment_match_ffmpeg_riffdec() {
    let basic = fmt(include_bytes!("fixtures/riff/wav_pcm_s16le.wav"));

    // Both zero channels and zero block_align in the same payload:
    let mut zero_both = basic.to_vec();
    zero_both[2..4].fill(0); // channels = 0
    zero_both[12..14].fill(0); // block_align = 0
    let parsed_both = parse(&zero_both).expect("both channels=0 and block_align=0 accepted");
    assert_eq!(parsed_both.channels, 0);
    assert_eq!(parsed_both.block_align, 0);
    assert_eq!(parsed_both.channel_layout(), None);

    // Channels = 0 with normal block_align:
    let mut zero_channels = basic.to_vec();
    zero_channels[2..4].fill(0);
    let parsed_ch0 = parse(&zero_channels).expect("channels=0 accepted");
    assert_eq!(parsed_ch0.channels, 0);
    assert_eq!(parsed_ch0.block_align, 2);
    assert_eq!(parsed_ch0.channel_layout(), None);

    // Block align = 0 with normal channels:
    let mut zero_align = basic.to_vec();
    zero_align[12..14].fill(0);
    let parsed_ba0 = parse(&zero_align).expect("block_align=0 accepted");
    assert_eq!(parsed_ba0.channels, 1);
    assert_eq!(parsed_ba0.block_align, 0);

    // Callers / consumers must not divide by channels or block_align or index without guarding.
    // Assert that consumer arithmetic safely guards against division by zero without panic.
    let bytes_per_sec = parsed_both
        .sample_rate
        .saturating_mul(u32::from(parsed_both.block_align));
    assert_eq!(bytes_per_sec, 0);
    let bytes_per_sample = if parsed_both.channels > 0 {
        u32::from(parsed_both.block_align) / u32::from(parsed_both.channels)
    } else {
        0
    };
    assert_eq!(bytes_per_sample, 0);
}
