// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Tests.TestData;

/// <summary>
/// Builds small Matroska files for tests: an EBML header, a Segment with an Info and a Tracks element. It only writes
/// bytes for the native probe to read; the connector under test never parses them (E-07).
/// </summary>
internal static class MatroskaFile
{
    /// <summary>One track to write.</summary>
    /// <param name="Number">The track number.</param>
    /// <param name="Type">1 video, 2 audio, 17 subtitle.</param>
    /// <param name="CodecId">The <c>CodecID</c> text.</param>
    /// <param name="Language">The <c>Language</c> text as UTF-8 bytes, or <see langword="null"/> to leave it out.</param>
    /// <param name="CodecPrivate">The <c>CodecPrivate</c> bytes, or <see langword="null"/> to leave it out.</param>
    public sealed record Track(int Number, int Type, string CodecId, byte[]? Language = null, byte[]? CodecPrivate = null);

    /// <summary>Writes a whole file.</summary>
    /// <param name="tracks">The tracks, in order.</param>
    /// <returns>The file bytes.</returns>
    public static byte[] Build(IEnumerable<Track> tracks)
    {
        var entries = tracks.SelectMany(TrackEntry).ToArray();
        var info = Element([0x15, 0x49, 0xA9, 0x66], Element([0x44, 0x89], BitConverter.GetBytes(1000.0).Reverse().ToArray()));
        var tracksElement = Element([0x16, 0x54, 0xAE, 0x6B], entries);
        var ebml = Element([0x1A, 0x45, 0xDF, 0xA3], Element([0x42, 0x82], "matroska"u8.ToArray()));
        return [.. ebml, .. Element([0x18, 0x53, 0x80, 0x67], [.. info, .. tracksElement])];
    }

    /// <summary>One element with a four-byte size field.</summary>
    /// <param name="id">The element ID bytes.</param>
    /// <param name="payload">The payload.</param>
    /// <returns>The element.</returns>
    public static byte[] Element(byte[] id, byte[] payload)
    {
        var length = payload.Length;
        return [.. id, (byte)(0x10 | (length >> 24)), (byte)(length >> 16), (byte)(length >> 8), (byte)length, .. payload];
    }

    private static byte[] TrackEntry(Track track)
    {
        var body = new List<byte>();
        body.AddRange(Element([0xD7], [(byte)track.Number]));
        body.AddRange(Element([0x73, 0xC5], [(byte)track.Number]));
        body.AddRange(Element([0x83], [(byte)track.Type]));
        body.AddRange(Element([0x86], System.Text.Encoding.ASCII.GetBytes(track.CodecId)));
        if (track.Language is not null)
        {
            body.AddRange(Element([0x22, 0xB5, 0x9C], track.Language));
        }

        if (track.CodecPrivate is not null)
        {
            body.AddRange(Element([0x63, 0xA2], track.CodecPrivate));
        }

        if (track.Type == 2)
        {
            body.AddRange(Element([0xE1], Element([0x9F], [2])));
        }

        return Element([0xAE], [.. body]);
    }
}
