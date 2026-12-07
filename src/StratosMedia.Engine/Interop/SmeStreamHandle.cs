// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace StratosMedia.Engine.Interop;

/// <summary>
/// Owns a native <c>sme_stream_t *</c> and the <see cref="GCHandle"/> its callbacks receive as <c>user_data</c>
/// (ABI-02). Release frees the native stream first (it waits for a callback in flight and stops all later ones),
/// then the GC handle, so no callback can see a freed <c>user_data</c>.
/// </summary>
internal sealed class SmeStreamHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    /// <summary>Creates an empty handle; the interop marshaller fills it.</summary>
    public SmeStreamHandle()
        : base(ownsHandle: true)
    {
    }

    /// <summary>The callbacks' <c>user_data</c>; freed after the native stream.</summary>
    internal GCHandle Source { get; set; }

    /// <inheritdoc />
    protected override bool ReleaseHandle()
    {
        var freed = NativeMethods.SmeStreamFree(handle) == (int)SmeStatus.Ok;
        if (Source.IsAllocated)
        {
            Source.Free();
        }

        return freed;
    }
}
