// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine.Tests.Streams;

/// <summary>A memory stream that can hide seeking, return short reads, throw, or run an action on each read.</summary>
internal sealed class TestStream(byte[] data, bool canSeek = true) : MemoryStream(data, writable: false)
{
    public Action? OnRead { get; init; }

    public Exception? ThrowOnRead { get; init; }

    /// <summary>When set, <see cref="ThrowOnRead"/> only fires on this read (1-based); earlier reads succeed.</summary>
    public int ThrowOnReadNumber { get; init; }

    public Exception? ThrowOnSeek { get; init; }

    public int MaxRead { get; init; } = int.MaxValue;

    public int Reads { get; private set; }

    public override bool CanSeek => canSeek && base.CanSeek;

    public override int Read(byte[] buffer, int offset, int count)
    {
        Reads++;
        OnRead?.Invoke();
        if (ThrowOnRead is { } error && (ThrowOnReadNumber == 0 || ThrowOnReadNumber == Reads))
        {
            throw error;
        }

        return base.Read(buffer, offset, Math.Min(count, MaxRead));
    }

    public override long Seek(long offset, SeekOrigin origin) =>
        ThrowOnSeek is null ? base.Seek(offset, origin) : throw ThrowOnSeek;
}
