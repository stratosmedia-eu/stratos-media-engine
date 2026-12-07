// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary><c>sme_format_info_t</c>: blittable, the same layout as the C struct.</summary>
[StructLayout(LayoutKind.Sequential)]
internal struct SmeFormatInfo
{
    /// <summary>One of the <c>SME_CONTAINER_*</c> values.</summary>
    public uint Container;

    /// <summary>Number of streams.</summary>
    public uint StreamCount;

    /// <summary><c>SME_FORMAT_HAS_*</c> bits.</summary>
    public uint Flags;

    /// <summary>Always 0.</summary>
    public uint Reserved;

    /// <summary>Duration in ticks of the duration's time base.</summary>
    public ulong DurationTicks;

    /// <summary>Numerator of the duration's time base.</summary>
    public ulong DurationTimeBaseNum;

    /// <summary>Denominator of the duration's time base.</summary>
    public ulong DurationTimeBaseDen;

    /// <summary>Duration in milliseconds, rounded to the nearest.</summary>
    public ulong DurationMs;

    /// <summary>Average bits per second.</summary>
    public ulong BitRate;
}
