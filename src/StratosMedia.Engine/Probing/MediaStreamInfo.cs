// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>One stream of a probed file, with the fields of the ffprobe JSON subset Jellyfin reads.</summary>
public sealed record MediaStreamInfo
{
    /// <summary>Position of the stream in the file (ffprobe's <c>index</c>).</summary>
    public required int Index { get; init; }

    /// <summary>What the stream carries.</summary>
    public required MediaStreamKind Kind { get; init; }

    /// <summary>ffprobe's <c>codec_name</c> (<c>h264</c>, <c>aac</c>; <c>unknown</c> when not recognised).</summary>
    public required string CodecName { get; init; }

    /// <summary>ffprobe's <c>profile</c> (<c>High</c>, <c>LC</c>), when known.</summary>
    public string? Profile { get; init; }

    /// <summary>Width in pixels (video), when known.</summary>
    public int? Width { get; init; }

    /// <summary>Height in pixels (video), when known.</summary>
    public int? Height { get; init; }

    /// <summary>ffprobe's <c>pix_fmt</c> (video), when known.</summary>
    public string? PixelFormat { get; init; }

    /// <summary>Samples per second (audio), when known.</summary>
    public int? SampleRate { get; init; }

    /// <summary>Channel count (audio), when known.</summary>
    public int? Channels { get; init; }

    /// <summary>ffprobe's <c>channel_layout</c> (<c>mono</c>, <c>5.1(side)</c>), when known.</summary>
    public string? ChannelLayout { get; init; }

    /// <summary>The unit of the stream's timestamps.</summary>
    public required Rational TimeBase { get; init; }

    /// <summary>The exact duration, when the container states one (MP4: in the movie's time base).</summary>
    public MediaTime? Duration { get; init; }

    /// <summary>The duration in milliseconds (rounded to the nearest), when known.</summary>
    public long? DurationMs { get; init; }

    /// <summary>
    /// The ISO 639-2 language tag ffprobe prints; <see langword="null"/> when it prints none (MP4 always has one,
    /// <c>und</c> when unset; Matroska none for <c>und</c>).
    /// </summary>
    public string? Language { get; init; }

    /// <summary>The stream is the default of its kind.</summary>
    public bool IsDefault { get; init; }

    /// <summary>The stream must be shown (forced subtitles).</summary>
    public bool IsForced { get; init; }

    /// <summary>The stream is for the hearing impaired.</summary>
    public bool IsHearingImpaired { get; init; }

    /// <summary>The stream is for the visually impaired.</summary>
    public bool IsVisualImpaired { get; init; }

    /// <summary>A commentary stream.</summary>
    public bool IsComment { get; init; }

    /// <summary>The stream in the original language.</summary>
    public bool IsOriginal { get; init; }

    /// <summary>A dubbed stream.</summary>
    public bool IsDub { get; init; }

    /// <summary>A cover picture stored as a stream.</summary>
    public bool IsAttachedPicture { get; init; }

    /// <summary>The codec configuration from the container (<c>avcC</c>, <c>CodecPrivate</c>); empty when not read.</summary>
    public ReadOnlyMemory<byte> CodecPrivate { get; init; }
}
