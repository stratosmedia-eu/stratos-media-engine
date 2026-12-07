// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using StratosMedia.Engine.Interop;
using StratosMedia.Engine.Probing;

namespace StratosMedia.Engine.Streams;

/// <summary>
/// A .NET <see cref="Stream"/> handed to the native engine as an <c>sme_stream_t</c> (ABI-02): the connector's main
/// input path. Cancellation reaches the engine twice: the token is checked in every callback, and
/// <see cref="Cancel"/> (registered on the token by callers) stops the native operation between callbacks.
/// </summary>
internal sealed class EngineStream : IDisposable
{
    private const ulong UnknownLength = ulong.MaxValue;

    private readonly SmeStreamHandle _handle;
    private readonly StreamSource _source;

    private EngineStream(SmeStreamHandle handle, StreamSource source)
    {
        _handle = handle;
        _source = source;
    }

    /// <summary>Creates the native stream over <paramref name="stream"/> (not disposed by this type).</summary>
    /// <param name="stream">A readable stream; seekable streams let the engine seek.</param>
    /// <param name="cancellationToken">Checked before every read and seek.</param>
    /// <returns>The engine stream.</returns>
    /// <exception cref="ArgumentException">Thrown when <paramref name="stream"/> cannot read.</exception>
    /// <exception cref="SmeException">Thrown when the native library fails.</exception>
    internal static EngineStream Create(Stream stream, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(stream);
        if (!stream.CanRead)
        {
            throw new ArgumentException("The stream cannot read.", nameof(stream));
        }

        var source = new StreamSource(stream, cancellationToken);
        var gcHandle = GCHandle.Alloc(source);
        var seek = stream.CanSeek ? NativeStreamCallbacks.SeekPointer : IntPtr.Zero;
        var length = stream.CanSeek ? (ulong)stream.Length : UnknownLength;
        var status = NativeMethods.SmeStreamCreate(
            NativeStreamCallbacks.ReadPointer, seek, GCHandle.ToIntPtr(gcHandle), length, out var handle);
        handle.Source = gcHandle;
        if (status != (int)SmeStatus.Ok)
        {
            handle.Dispose();
            if (gcHandle.IsAllocated)
            {
                gcHandle.Free();
            }

            source.Dispose();
            NativeError.ThrowIfFailed(status, "sme_stream_create");
        }

        return new EngineStream(handle, source);
    }

    /// <summary>Stops the running native operation at its next read or seek; safe from any thread.</summary>
    internal void Cancel()
    {
        if (!_handle.IsClosed)
        {
            NativeMethods.SmeStreamCancel(_handle);
        }
    }

    /// <summary>Probes the stream from its start (<c>sme_probe_open</c>).</summary>
    /// <returns>The media information, or the problem the engine found.</returns>
    /// <exception cref="OperationCanceledException">Thrown when the token was cancelled.</exception>
    /// <exception cref="SmeException">Thrown when the native call fails.</exception>
    internal ProbeResult Probe()
    {
        var status = NativeMethods.SmeProbeOpen(_handle, out var probe, out var offset);
        var result = ProbeReader.Interpret(status, probe, offset);
        if (result is null)
        {
            ThrowIfFailed(status, "sme_probe_open");
        }

        return result ?? throw new SmeException(SmeStatus.Internal, "sme_probe_open returned no result.");
    }

    /// <summary>Reads through the native stream into <paramref name="output"/>; for tests and benchmarks.</summary>
    /// <param name="output">Receives the bytes.</param>
    /// <returns>The count; 0 at the end.</returns>
    internal int Read(Span<byte> output)
    {
        var status = NativeMethods.SmeStreamRead(_handle, output, (nuint)output.Length, out var read);
        ThrowIfFailed(status, "sme_stream_read");
        return checked((int)read);
    }

    /// <summary>Frees the native stream (waiting for a callback in flight), then the pooled buffer.</summary>
    public void Dispose()
    {
        _handle.Dispose();
        _source.Dispose();
    }

    private void ThrowIfFailed(int status, string function)
    {
        if (status == (int)SmeStatus.Cancelled)
        {
            _source.CancellationToken.ThrowIfCancellationRequested();
        }

        if (status == (int)SmeStatus.Io && _source.Error is { } error)
        {
            ExceptionDispatchInfo.Throw(error);
        }

        NativeError.ThrowIfFailed(status, function);
    }
}
