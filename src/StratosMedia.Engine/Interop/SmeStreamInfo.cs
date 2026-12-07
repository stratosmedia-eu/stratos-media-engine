// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary><c>sme_stream_info_t</c>: blittable, the same layout as the C struct.</summary>
[StructLayout(LayoutKind.Sequential)]
internal struct SmeStreamInfo
{
    /// <summary>Position of the stream in the file.</summary>
    public uint Index;

    /// <summary>One of the <c>SME_STREAM_KIND_*</c> values.</summary>
    public uint Kind;

    /// <summary><c>SME_STREAM_*</c> flag bits.</summary>
    public uint Flags;

    /// <summary>Width in pixels; 0 when unknown.</summary>
    public uint Width;

    /// <summary>Height in pixels; 0 when unknown.</summary>
    public uint Height;

    /// <summary>Samples per second; 0 when unknown.</summary>
    public uint SampleRate;

    /// <summary>Channel count; 0 when unknown.</summary>
    public uint Channels;

    /// <summary>Always 0.</summary>
    public uint Reserved;

    /// <summary>Numerator of the stream's time base.</summary>
    public ulong TimeBaseNum;

    /// <summary>Denominator of the stream's time base.</summary>
    public ulong TimeBaseDen;

    /// <summary>Duration in ticks of the duration's time base.</summary>
    public ulong DurationTicks;

    /// <summary>Numerator of the duration's time base.</summary>
    public ulong DurationTimeBaseNum;

    /// <summary>Denominator of the duration's time base.</summary>
    public ulong DurationTimeBaseDen;

    /// <summary>Duration in milliseconds, rounded to the nearest.</summary>
    public ulong DurationMs;
}
