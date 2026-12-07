// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Text;
using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine.Probing;

/// <summary>
/// Turns a native probe result (<c>sme_probe_t</c>) into managed records: the numbers from the fixed structs,
/// text and bytes through <c>sme_probe_stream_bytes</c>. No parsing here (E-07): every value comes from the engine.
/// </summary>
internal static class ProbeReader
{
    private const uint FieldCodecName = 1;
    private const uint FieldLanguage = 2;
    private const uint FieldProfile = 3;
    private const uint FieldPixelFormat = 4;
    private const uint FieldChannelLayout = 5;
    private const uint FieldCodecPrivate = 6;

    private const uint FormatHasDuration = 1;
    private const uint FormatHasBitRate = 2;
    private const uint StreamHasDuration = 1;
    private const uint StreamDefault = 2;
    private const uint StreamForced = 4;
    private const uint StreamHearingImpaired = 8;
    private const uint StreamVisualImpaired = 16;
    private const uint StreamComment = 32;
    private const uint StreamOriginal = 64;
    private const uint StreamDub = 128;
    private const uint StreamAttachedPicture = 256;

    // Codec names, languages and layouts are short; a longer field (codec private data) takes a second call.
    private const int StackBufferSize = 128;

    private delegate int CopyBytes(Span<byte> output, nuint capacity, out nuint length);

    /// <summary>
    /// The outcome of <c>sme_probe_open</c> / <c>sme_probe_open_memory</c>. Call it right after the native call, on the
    /// same thread, so the last error still belongs to it. Takes ownership of <paramref name="probe"/>.
    /// </summary>
    /// <param name="status">The status the open call returned.</param>
    /// <param name="probe">The handle it wrote (invalid unless the status is OK).</param>
    /// <param name="malformedOffset">The offset it wrote.</param>
    /// <returns>The result, or <see langword="null"/> for any other status (the caller throws).</returns>
    /// <exception cref="SmeException">Thrown when a getter fails (a broken native contract).</exception>
    internal static ProbeResult? Interpret(int status, SmeProbeHandle probe, ulong malformedOffset)
    {
        using (probe)
        {
            return (SmeStatus)status switch
            {
                SmeStatus.Ok => ProbeResult.Success(Read(probe)),
                SmeStatus.Malformed => ProbeResult.Failure(
                    new ProbeProblem(ProbeProblemKind.Malformed, checked((long)malformedOffset), NativeError.LastErrorText())),
                SmeStatus.Unsupported => ProbeResult.Failure(
                    new ProbeProblem(ProbeProblemKind.Unsupported, null, NativeError.LastErrorText())),
                _ => null,
            };
        }
    }

    private static MediaInfo Read(SmeProbeHandle probe)
    {
        NativeError.ThrowIfFailed(NativeMethods.SmeProbeFormat(probe, out var format), "sme_probe_format");
        var formatName = Text(
            (Span<byte> output, nuint capacity, out nuint length) =>
                NativeMethods.SmeProbeFormatName(probe, output, capacity, out length),
            "sme_probe_format_name");
        var streams = new MediaStreamInfo[format.StreamCount];
        for (var i = 0u; i < format.StreamCount; i++)
        {
            streams[i] = ReadStream(probe, i);
        }

        var hasDuration = (format.Flags & FormatHasDuration) != 0;
        return new MediaInfo
        {
            Container = (ContainerFormat)format.Container,
            FormatName = formatName,
            Duration = hasDuration
                ? new MediaTime(format.DurationTicks, new Rational(format.DurationTimeBaseNum, format.DurationTimeBaseDen))
                : null,
            DurationMs = hasDuration ? checked((long)format.DurationMs) : null,
            BitRate = (format.Flags & FormatHasBitRate) != 0 ? checked((long)format.BitRate) : null,
            Streams = streams,
        };
    }

    private static MediaStreamInfo ReadStream(SmeProbeHandle probe, uint index)
    {
        NativeError.ThrowIfFailed(NativeMethods.SmeProbeStreamInfo(probe, index, out var info), "sme_probe_stream_info");
        var hasDuration = (info.Flags & StreamHasDuration) != 0;
        return new MediaStreamInfo
        {
            Index = checked((int)info.Index),
            Kind = Enum.IsDefined((MediaStreamKind)info.Kind) ? (MediaStreamKind)info.Kind : MediaStreamKind.Unknown,
            CodecName = Field(probe, index, FieldCodecName),
            Profile = OptionalField(probe, index, FieldProfile),
            Width = Positive(info.Width),
            Height = Positive(info.Height),
            PixelFormat = OptionalField(probe, index, FieldPixelFormat),
            SampleRate = Positive(info.SampleRate),
            Channels = Positive(info.Channels),
            ChannelLayout = OptionalField(probe, index, FieldChannelLayout),
            TimeBase = new Rational(info.TimeBaseNum, info.TimeBaseDen),
            Duration = hasDuration
                ? new MediaTime(info.DurationTicks, new Rational(info.DurationTimeBaseNum, info.DurationTimeBaseDen))
                : null,
            DurationMs = hasDuration ? checked((long)info.DurationMs) : null,
            Language = OptionalField(probe, index, FieldLanguage),
            IsDefault = (info.Flags & StreamDefault) != 0,
            IsForced = (info.Flags & StreamForced) != 0,
            IsHearingImpaired = (info.Flags & StreamHearingImpaired) != 0,
            IsVisualImpaired = (info.Flags & StreamVisualImpaired) != 0,
            IsComment = (info.Flags & StreamComment) != 0,
            IsOriginal = (info.Flags & StreamOriginal) != 0,
            IsDub = (info.Flags & StreamDub) != 0,
            IsAttachedPicture = (info.Flags & StreamAttachedPicture) != 0,
            CodecPrivate = Bytes(StreamCopy(probe, index, FieldCodecPrivate), "sme_probe_stream_bytes"),
        };
    }

    private static int? Positive(uint value) => value == 0 ? null : checked((int)value);

    private static string Field(SmeProbeHandle probe, uint index, uint field) =>
        Text(StreamCopy(probe, index, field), "sme_probe_stream_bytes");

    private static string? OptionalField(SmeProbeHandle probe, uint index, uint field) =>
        Field(probe, index, field) is { Length: > 0 } text ? text : null;

    private static CopyBytes StreamCopy(SmeProbeHandle probe, uint index, uint field) =>
        (Span<byte> output, nuint capacity, out nuint length) =>
            NativeMethods.SmeProbeStreamBytes(probe, index, field, output, capacity, out length);

    private static string Text(CopyBytes copy, string function)
    {
        Span<byte> stackBuffer = stackalloc byte[StackBufferSize];
        var status = copy(stackBuffer, (nuint)stackBuffer.Length, out var length);
        if (status == (int)SmeStatus.Ok)
        {
            return Encoding.UTF8.GetString(stackBuffer[..checked((int)length)]);
        }

        return Encoding.UTF8.GetString(Bytes(copy, function).Span);
    }

    private static ReadOnlyMemory<byte> Bytes(CopyBytes copy, string function)
    {
        var status = copy(Span<byte>.Empty, 0, out var length);
        if (status == (int)SmeStatus.Ok)
        {
            return ReadOnlyMemory<byte>.Empty;
        }

        if (status != (int)SmeStatus.BufferTooSmall)
        {
            NativeError.ThrowIfFailed(status, function);
        }

        var buffer = new byte[checked((int)length)];
        NativeError.ThrowIfFailed(copy(buffer, (nuint)buffer.Length, out length), function);
        return buffer.AsMemory(0, checked((int)length));
    }
}
