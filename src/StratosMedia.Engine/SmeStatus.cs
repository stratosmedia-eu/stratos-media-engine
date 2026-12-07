// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine;

/// <summary>Status codes of the native library (<c>SME_*</c> in <c>sme.h</c>).</summary>
public enum SmeStatus
{
    /// <summary>The call succeeded.</summary>
    Ok = 0,

    /// <summary>A pointer, length or text passed to the library was not valid.</summary>
    InvalidArgument = 1,

    /// <summary>The output buffer was too small.</summary>
    BufferTooSmall = 2,

    /// <summary>A bug inside the native library; the call had no effect.</summary>
    Internal = 3,

    /// <summary>A handle was already freed or was not issued by the library (ABI-01).</summary>
    InvalidHandle = 4,

    /// <summary>Reading or seeking the caller's input failed (ABI-02).</summary>
    Io = 5,

    /// <summary>The operation was cancelled (ABI-02).</summary>
    Cancelled = 6,

    /// <summary>The input breaks its format's rules or one of the engine's limits (a normal outcome for a bad file).</summary>
    Malformed = 7,

    /// <summary>The input may be fine, but the engine cannot read it yet.</summary>
    Unsupported = 8,
}
