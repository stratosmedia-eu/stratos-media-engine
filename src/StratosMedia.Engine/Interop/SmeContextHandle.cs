// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using Microsoft.Win32.SafeHandles;

namespace StratosMedia.Engine.Interop;

/// <summary>
/// Owns a native <c>sme_context_t *</c> (ABI-01): frees it exactly once, also when the caller forgets to dispose it.
/// The pattern every later native handle copies.
/// </summary>
internal sealed class SmeContextHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    /// <summary>Creates an empty handle; the interop marshaller fills it.</summary>
    public SmeContextHandle()
        : base(ownsHandle: true)
    {
    }

    /// <inheritdoc />
    protected override bool ReleaseHandle() => NativeMethods.SmeContextFree(handle) == (int)SmeStatus.Ok;
}
