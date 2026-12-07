// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>What a stream carries (ffprobe's <c>codec_type</c>; <c>SME_STREAM_KIND_*</c>).</summary>
public enum MediaStreamKind
{
    /// <summary>A kind this version of the connector does not know.</summary>
    Unknown = 0,

    /// <summary>Video.</summary>
    Video = 1,

    /// <summary>Audio.</summary>
    Audio = 2,

    /// <summary>Subtitles.</summary>
    Subtitle = 3,

    /// <summary>An attachment (a font in Matroska).</summary>
    Attachment = 4,

    /// <summary>Anything else (timed metadata, data).</summary>
    Data = 5,
}
