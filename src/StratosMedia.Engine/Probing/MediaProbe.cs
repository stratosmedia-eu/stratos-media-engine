// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine.Interop;
using StratosMedia.Engine.Streams;

namespace StratosMedia.Engine.Probing;

/// <summary>
/// Probes media files with the native engine (PROBE-01): the container, its duration and bit rate, and each
/// stream's codec, size, sample rate, language and flags. The engine does all parsing (E-07); this class hands it the
/// bytes and turns its result into records. A malformed or unsupported file is a <see cref="ProbeResult"/> with a
/// <see cref="ProbeProblem"/>, not an exception.
/// </summary>
public static class MediaProbe
{
    /// <summary>Probes <paramref name="stream"/> from its start on the thread pool; cancellation stops the engine.</summary>
    /// <param name="stream">A readable, seekable stream (MP4 keeps its index anywhere in the file); not disposed.</param>
    /// <param name="cancellationToken">Cancels the probe.</param>
    /// <returns>The media information, or the problem the engine found.</returns>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="stream"/> is <see langword="null"/>.</exception>
    /// <exception cref="ArgumentException">Thrown when <paramref name="stream"/> cannot read or seek.</exception>
    /// <exception cref="OperationCanceledException">Thrown when <paramref name="cancellationToken"/> was cancelled.</exception>
    /// <exception cref="IOException">Thrown (as the stream threw it) when reading <paramref name="stream"/> fails.</exception>
    /// <exception cref="SmeException">Thrown when the native library fails.</exception>
    public static async Task<ProbeResult> ProbeAsync(Stream stream, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(stream);
        if (!stream.CanSeek)
        {
            throw new ArgumentException("The engine probes seekable streams only.", nameof(stream));
        }

        cancellationToken.ThrowIfCancellationRequested();
        using var engineStream = EngineStream.Create(stream, cancellationToken);
        using var registration = cancellationToken.Register(engineStream.Cancel);
        return await Task.Run(engineStream.Probe, cancellationToken).ConfigureAwait(false);
    }

    /// <summary>Probes bytes already in memory; the engine reads them in place (no copy).</summary>
    /// <param name="data">The whole file.</param>
    /// <returns>The media information, or the problem the engine found.</returns>
    /// <exception cref="SmeException">Thrown when the native library fails.</exception>
    public static ProbeResult Probe(ReadOnlySpan<byte> data)
    {
        var status = NativeMethods.SmeProbeOpenMemory(data, (nuint)data.Length, out var probe, out var offset);
        var result = ProbeReader.Interpret(status, probe, offset);
        if (result is null)
        {
            NativeError.ThrowIfFailed(status, "sme_probe_open_memory");
        }

        return result ?? throw new SmeException(SmeStatus.Internal, "sme_probe_open_memory returned no result.");
    }
}
