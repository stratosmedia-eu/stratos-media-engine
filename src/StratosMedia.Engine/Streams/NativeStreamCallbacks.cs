// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;
using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine.Streams;

/// <summary>
/// The read and seek callbacks every native stream uses (ABI-02). One static delegate each, alive for the process, so
/// the function pointers never dangle. The native buffer is filled with one <see cref="Marshal.Copy(byte[], int, IntPtr, int)"/>
/// from a pooled array: our C# has no <c>unsafe</c> code (security.md), so this one copy is the price of the pull model;
/// input already in memory goes through <c>sme_probe_open_memory</c> without any copy.
/// </summary>
internal static class NativeStreamCallbacks
{
    private static readonly NativeReadCallback ReadDelegate = Read;
    private static readonly NativeSeekCallback SeekDelegate = Seek;

    /// <summary>The <c>sme_read_fn</c> pointer.</summary>
    internal static readonly IntPtr ReadPointer = Marshal.GetFunctionPointerForDelegate(ReadDelegate);

    /// <summary>The <c>sme_seek_fn</c> pointer.</summary>
    internal static readonly IntPtr SeekPointer = Marshal.GetFunctionPointerForDelegate(SeekDelegate);

    private static int Read(IntPtr userData, IntPtr buffer, nuint capacity, IntPtr read)
    {
        // Nothing may unwind into native code (sme.h): every exception becomes a status.
        if (GCHandle.FromIntPtr(userData).Target is not StreamSource source)
        {
            return (int)SmeStatus.Io;
        }

        try
        {
            if (source.CancellationToken.IsCancellationRequested)
            {
                return (int)SmeStatus.Cancelled;
            }

            var wanted = (int)Math.Min(capacity, (nuint)StreamSource.MaxChunk);
            var staging = source.Buffer(wanted);
            var count = source.Stream.Read(staging, 0, wanted);
            Marshal.Copy(staging, 0, buffer, count);
            Marshal.WriteIntPtr(read, count);
            return (int)SmeStatus.Ok;
        }
        catch (OperationCanceledException)
        {
            return (int)SmeStatus.Cancelled;
        }
        catch (Exception ex)
        {
            source.Error ??= ex;
            return (int)SmeStatus.Io;
        }
    }

    private static int Seek(IntPtr userData, ulong offset)
    {
        if (GCHandle.FromIntPtr(userData).Target is not StreamSource source)
        {
            return (int)SmeStatus.Io;
        }

        try
        {
            if (source.CancellationToken.IsCancellationRequested)
            {
                return (int)SmeStatus.Cancelled;
            }

            source.Stream.Seek(checked((long)offset), SeekOrigin.Begin);
            return (int)SmeStatus.Ok;
        }
        catch (OperationCanceledException)
        {
            return (int)SmeStatus.Cancelled;
        }
        catch (Exception ex)
        {
            source.Error ??= ex;
            return (int)SmeStatus.Io;
        }
    }
}
