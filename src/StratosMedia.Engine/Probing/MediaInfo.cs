// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>What the engine found in a file: the container's facts and its streams.</summary>
public sealed record MediaInfo
{
    /// <summary>The container family.</summary>
    public required ContainerFormat Container { get; init; }

    /// <summary>ffprobe's <c>format_name</c> (<c>mov,mp4,m4a,3gp,3g2,mj2</c>).</summary>
    public required string FormatName { get; init; }

    /// <summary>The exact duration of the whole file, when known.</summary>
    public MediaTime? Duration { get; init; }

    /// <summary>The duration in milliseconds (rounded to the nearest), when known.</summary>
    public long? DurationMs { get; init; }

    /// <summary>Average bits per second over the whole file, when known.</summary>
    public long? BitRate { get; init; }

    /// <summary>The streams in file order.</summary>
    public required IReadOnlyList<MediaStreamInfo> Streams { get; init; }
}
