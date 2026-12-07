// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Probing;

/// <summary>The container family of a probed file (<c>SME_CONTAINER_*</c>).</summary>
public enum ContainerFormat
{
    /// <summary>Not named.</summary>
    Unknown = 0,

    /// <summary>ISO-BMFF: MP4, MOV, M4A, fragmented MP4.</summary>
    Mp4 = 1,

    /// <summary>Matroska or WebM.</summary>
    Matroska = 2,

    /// <summary>MPEG transport stream.</summary>
    MpegTs = 3,
}
