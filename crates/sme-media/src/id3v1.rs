// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported ID3v1 tag parsing, 2026-10-26.
// Derived from: ffmpeg/libavformat/id3v1.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/id3v1.h @ 1041abdc962f

//! Reads title, artist, album, date, comment, track, and genre from a trailing ID3v1 tag.

use crate::malformed::Malformed;

/// ID3v1 tag size in bytes.
pub const ID3V1_TAG_BYTES: usize = 128;
/// Maximum recognized genre code (`ff_id3v1_genre_str` contains entries 0 through 191).
pub const MAX_ID3V1_GENRE: u8 = 191;
const GENRES: [&str; 192] = [
    "Blues",
    "Classic Rock",
    "Country",
    "Dance",
    "Disco",
    "Funk",
    "Grunge",
    "Hip-Hop",
    "Jazz",
    "Metal",
    "New Age",
    "Oldies",
    "Other",
    "Pop",
    "R&B",
    "Rap",
    "Reggae",
    "Rock",
    "Techno",
    "Industrial",
    "Alternative",
    "Ska",
    "Death Metal",
    "Pranks",
    "Soundtrack",
    "Euro-Techno",
    "Ambient",
    "Trip-Hop",
    "Vocal",
    "Jazz+Funk",
    "Fusion",
    "Trance",
    "Classical",
    "Instrumental",
    "Acid",
    "House",
    "Game",
    "Sound Clip",
    "Gospel",
    "Noise",
    "AlternRock",
    "Bass",
    "Soul",
    "Punk",
    "Space",
    "Meditative",
    "Instrumental Pop",
    "Instrumental Rock",
    "Ethnic",
    "Gothic",
    "Darkwave",
    "Techno-Industrial",
    "Electronic",
    "Pop-Folk",
    "Eurodance",
    "Dream",
    "Southern Rock",
    "Comedy",
    "Cult",
    "Gangsta",
    "Top 40",
    "Christian Rap",
    "Pop/Funk",
    "Jungle",
    "Native American",
    "Cabaret",
    "New Wave",
    "Psychedelic",
    "Rave",
    "Showtunes",
    "Trailer",
    "Lo-Fi",
    "Tribal",
    "Acid Punk",
    "Acid Jazz",
    "Polka",
    "Retro",
    "Musical",
    "Rock & Roll",
    "Hard Rock",
    "Folk",
    "Folk-Rock",
    "National Folk",
    "Swing",
    "Fast Fusion",
    "Bebop",
    "Latin",
    "Revival",
    "Celtic",
    "Bluegrass",
    "Avantgarde",
    "Gothic Rock",
    "Progressive Rock",
    "Psychedelic Rock",
    "Symphonic Rock",
    "Slow Rock",
    "Big Band",
    "Chorus",
    "Easy Listening",
    "Acoustic",
    "Humour",
    "Speech",
    "Chanson",
    "Opera",
    "Chamber Music",
    "Sonata",
    "Symphony",
    "Booty Bass",
    "Primus",
    "Porn Groove",
    "Satire",
    "Slow Jam",
    "Club",
    "Tango",
    "Samba",
    "Folklore",
    "Ballad",
    "Power Ballad",
    "Rhythmic Soul",
    "Freestyle",
    "Duet",
    "Punk Rock",
    "Drum Solo",
    "A Cappella",
    "Euro-House",
    "Dance Hall",
    "Goa",
    "Drum & Bass",
    "Club-House",
    "Hardcore Techno",
    "Terror",
    "Indie",
    "BritPop",
    "Negerpunk",
    "Polsk Punk",
    "Beat",
    "Christian Gangsta Rap",
    "Heavy Metal",
    "Black Metal",
    "Crossover",
    "Contemporary Christian",
    "Christian Rock",
    "Merengue",
    "Salsa",
    "Thrash Metal",
    "Anime",
    "Jpop",
    "Synthpop",
    "Abstract",
    "Art Rock",
    "Baroque",
    "Bhangra",
    "Big Beat",
    "Breakbeat",
    "Chillout",
    "Downtempo",
    "Dub",
    "EBM",
    "Eclectic",
    "Electro",
    "Electroclash",
    "Emo",
    "Experimental",
    "Garage",
    "Global",
    "IDM",
    "Illbient",
    "Industro-Goth",
    "Jam Band",
    "Krautrock",
    "Leftfield",
    "Lounge",
    "Math Rock",
    "New Romantic",
    "Nu-Breakz",
    "Post-Punk",
    "Post-Rock",
    "Psytrance",
    "Shoegaze",
    "Space Rock",
    "Trop Rock",
    "World Music",
    "Neoclassical",
    "Audiobook",
    "Audio Theatre",
    "Neue Deutsche Welle",
    "Podcast",
    "Indie Rock",
    "G-Funk",
    "Dubstep",
    "Garage Rock",
    "Psybient",
];

/// Look up an ID3v1 genre code using the shared genre table.
pub fn genre_name(code: u8) -> Option<&'static str> {
    GENRES.get(usize::from(code)).copied()
}

/// Fields read from one ID3v1 or ID3v1.1 tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Id3v1Tags {
    /// Track title (30-byte field).
    pub title: Option<String>,
    /// Lead artist (30-byte field).
    pub artist: Option<String>,
    /// Album name (30-byte field).
    pub album: Option<String>,
    /// Four-byte date field.
    pub date: Option<String>,
    /// Comment (30 bytes for ID3v1, or 28 bytes plus track for ID3v1.1).
    pub comment: Option<String>,
    /// ID3v1.1 track number, when its marker and value are present.
    pub track: Option<u8>,
    /// Genre name for codes 0 through 191.
    pub genre: Option<&'static str>,
}

/// Read an ID3v1 tag from the final 128 bytes of a file, if present.
pub fn parse(data: &[u8]) -> Result<Option<Id3v1Tags>, Malformed> {
    if data.len() <= ID3V1_TAG_BYTES {
        return Ok(None);
    }
    let start = data
        .len()
        .checked_sub(ID3V1_TAG_BYTES)
        .ok_or(Malformed::new(0, "ID3v1 offset underflow"))?;
    let tag = data
        .get(start..)
        .ok_or(Malformed::new(start as u64, "truncated ID3v1 tag"))?;
    parse_tag(tag)
}

/// Parse a 128-byte ID3v1 tag block. Non-`TAG` blocks return `None`.
pub fn parse_tag(tag: &[u8]) -> Result<Option<Id3v1Tags>, Malformed> {
    if tag.len() != ID3V1_TAG_BYTES {
        return Err(Malformed::new(tag.len() as u64, "ID3v1 tag must be exactly 128 bytes"));
    }
    if tag.get(..3) != Some(b"TAG".as_slice()) {
        return Ok(None);
    }
    let title = text_field(tag, 3, 30)?;
    let artist = text_field(tag, 33, 30)?;
    let album = text_field(tag, 63, 30)?;
    let date = text_field(tag, 93, 4)?;
    let comment = text_field(tag, 97, 30)?;
    let track = if tag.get(125).copied() == Some(0) {
        tag.get(126).copied().filter(|track| *track != 0)
    } else {
        None
    };
    let genre = tag
        .get(127)
        .copied()
        .and_then(|index| GENRES.get(usize::from(index)).copied());
    Ok(Some(Id3v1Tags {
        title,
        artist,
        album,
        date,
        comment,
        track,
        genre,
    }))
}

fn text_field(tag: &[u8], start: usize, length: usize) -> Result<Option<String>, Malformed> {
    let end = start
        .checked_add(length)
        .ok_or(Malformed::new(start as u64, "ID3v1 field offset overflow"))?;
    let bytes = tag
        .get(start..end)
        .ok_or(Malformed::new(tag.len() as u64, "truncated ID3v1 field"))?;
    let mut value = Vec::new();
    let mut trailing_space = None;
    for byte in bytes.iter().copied().take(511) {
        if byte == 0 {
            break;
        }
        if byte == b' ' {
            if trailing_space.is_none() {
                trailing_space = Some(value.len());
            }
        } else {
            trailing_space = None;
        }
        value.push(byte);
    }
    if let Some(trim_at) = trailing_space {
        value.truncate(trim_at);
    }
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&value).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::{ID3V1_TAG_BYTES, parse, parse_tag};

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/mp3/mp3_id3v1.mp3");

    fn write_field(bytes: &mut [u8], start: usize, length: usize, value: &[u8]) {
        let field = bytes.get_mut(start..start + length).expect("tag field range");
        field.fill(b' ');
        field
            .get_mut(..value.len())
            .expect("field value fits")
            .copy_from_slice(value);
    }

    fn tag() -> Vec<u8> {
        let mut bytes = vec![0; ID3V1_TAG_BYTES];
        bytes.get_mut(..3).expect("signature field").copy_from_slice(b"TAG");
        write_field(&mut bytes, 3, 30, b"Test Title");
        write_field(&mut bytes, 33, 30, b"Test Artist");
        write_field(&mut bytes, 63, 30, b"Test Album");
        write_field(&mut bytes, 93, 4, b"2026");
        write_field(&mut bytes, 97, 28, b"Test Comment");
        *bytes.get_mut(125).expect("comment marker") = 0;
        *bytes.get_mut(126).expect("track number") = 3;
        *bytes.get_mut(127).expect("genre") = 17;
        bytes
    }

    #[test]
    fn generated_fixture_fields_match_ffprobe() {
        let parsed = parse(FIXTURE).expect("MP3 with trailing ID3v1").expect("ID3v1 tag");
        assert_eq!(parsed.title.as_deref(), Some("Test Title"));
        assert_eq!(parsed.artist.as_deref(), Some("Test Artist"));
        assert_eq!(parsed.album.as_deref(), Some("Test Album"));
        assert_eq!(parsed.date.as_deref(), Some("2026"));
        assert_eq!(parsed.comment.as_deref(), Some("Test Comment"));
        assert_eq!(parsed.track, Some(3));
        assert_eq!(parsed.genre, Some("Rock"));
    }

    #[test]
    fn parses_v11_track_and_v10_comment_without_track() {
        let bytes = tag();
        let parsed = parse_tag(&bytes).expect("ID3v1.1").expect("tag");
        assert_eq!(parsed.track, Some(3));
        assert_eq!(parsed.genre, Some("Rock"));
        let mut v10 = bytes;
        v10[125] = b'!';
        assert_eq!(parse_tag(&v10).expect("ID3v1.0").expect("tag").track, None);
    }

    #[test]
    fn unknown_signature_and_genre_are_not_metadata() {
        let mut bytes = tag();
        bytes[0] = b'X';
        assert!(parse_tag(&bytes).expect("unknown tag").is_none());
        let mut bytes = tag();
        bytes[127] = 192;
        assert_eq!(parse_tag(&bytes).expect("unknown genre").expect("tag").genre, None);
        assert!(
            parse(&[0; ID3V1_TAG_BYTES])
                .expect("ID3v1 reader requires file data before tag")
                .is_none()
        );
    }

    #[test]
    fn truncated_tag_is_rejected() {
        assert!(parse_tag(&[0; 127]).is_err());
        let bytes = tag();
        for length in 0..ID3V1_TAG_BYTES {
            assert!(parse_tag(bytes.get(..length).unwrap_or_default()).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_tag_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = parse(&bytes);
            let _ = parse_tag(&bytes);
        }
    }
}
