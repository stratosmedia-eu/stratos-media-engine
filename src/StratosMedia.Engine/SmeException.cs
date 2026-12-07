// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

namespace StratosMedia.Engine;

/// <summary>Thrown when the native library reports an error or does not match this assembly.</summary>
public sealed class SmeException : Exception
{
    /// <summary>Creates an exception with <see cref="SmeStatus.Internal"/>.</summary>
    public SmeException()
        : this(SmeStatus.Internal, "The native engine failed.")
    {
    }

    /// <summary>Creates an exception with <see cref="SmeStatus.Internal"/>.</summary>
    /// <param name="message">What went wrong.</param>
    public SmeException(string message)
        : this(SmeStatus.Internal, message)
    {
    }

    /// <summary>Creates an exception with <see cref="SmeStatus.Internal"/> and an inner exception.</summary>
    /// <param name="message">What went wrong.</param>
    /// <param name="innerException">The cause.</param>
    public SmeException(string message, Exception innerException)
        : base(message, innerException)
    {
        Status = SmeStatus.Internal;
    }

    /// <summary>Creates an exception for a status the native library returned.</summary>
    /// <param name="status">The status.</param>
    /// <param name="message">What went wrong.</param>
    public SmeException(SmeStatus status, string message)
        : base(message)
    {
        Status = status;
    }

    /// <summary>The status the native library returned.</summary>
    public SmeStatus Status { get; }
}
