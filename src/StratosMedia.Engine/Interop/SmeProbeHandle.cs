// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using Microsoft.Win32.SafeHandles;

namespace StratosMedia.Engine.Interop;

/// <summary>Owns a native <c>sme_probe_t *</c> (a probe result); release calls <c>sme_probe_free</c>.</summary>
internal sealed class SmeProbeHandle : SafeHandleZeroOrMinusOneIsInvalid
{
    /// <summary>Creates an empty handle; the interop marshaller fills it.</summary>
    public SmeProbeHandle()
        : base(ownsHandle: true)
    {
    }

    /// <inheritdoc />
    protected override bool ReleaseHandle() => NativeMethods.SmeProbeFree(handle) == (int)SmeStatus.Ok;
}
