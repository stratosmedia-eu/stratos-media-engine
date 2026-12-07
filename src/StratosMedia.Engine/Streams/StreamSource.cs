// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Buffers;

namespace StratosMedia.Engine.Streams;

/// <summary>
/// The .NET side of one native stream (ABI-02): the caller's <see cref="Stream"/>, its cancellation token, a pooled
/// staging buffer, and the exception a callback caught (re-thrown after the native call returns).
/// </summary>
internal sealed class StreamSource : IDisposable
{
    /// <summary>Largest staging buffer: a native request above it is answered with fewer bytes (allowed by sme.h).</summary>
    internal const int MaxChunk = 1024 * 1024;

    private byte[]? _buffer;

    /// <summary>Wraps <paramref name="stream"/>.</summary>
    /// <param name="stream">The input; not disposed by this type.</param>
    /// <param name="cancellationToken">Checked before every read and seek.</param>
    internal StreamSource(Stream stream, CancellationToken cancellationToken)
    {
        Stream = stream;
        CancellationToken = cancellationToken;
    }

    /// <summary>The input.</summary>
    internal Stream Stream { get; }

    /// <summary>The caller's cancellation.</summary>
    internal CancellationToken CancellationToken { get; }

    /// <summary>The first exception a callback caught; <see langword="null"/> when none.</summary>
    internal Exception? Error { get; set; }

    /// <summary>A staging buffer of at least <paramref name="size"/> bytes (at most <see cref="MaxChunk"/>).</summary>
    /// <param name="size">Bytes wanted.</param>
    /// <returns>The buffer; it may be longer.</returns>
    internal byte[] Buffer(int size)
    {
        if (_buffer is null || _buffer.Length < size)
        {
            if (_buffer is not null)
            {
                ArrayPool<byte>.Shared.Return(_buffer);
            }

            _buffer = ArrayPool<byte>.Shared.Rent(size);
        }

        return _buffer;
    }

    /// <summary>Returns the staging buffer to the pool.</summary>
    public void Dispose()
    {
        if (_buffer is not null)
        {
            ArrayPool<byte>.Shared.Return(_buffer);
            _buffer = null;
        }
    }
}
