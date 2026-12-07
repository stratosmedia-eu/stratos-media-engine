// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Text;

namespace StratosMedia.Engine.Interop;

/// <summary>Turns a failed native status into an <see cref="SmeException"/> with the native last-error text (ABI-01).</summary>
internal static class NativeError
{
    // sme.h: the text is at most 512 bytes, so one stack buffer always fits.
    private const int MaxTextBytes = 512;

    /// <summary>Throws when <paramref name="status"/> is not <see cref="SmeStatus.Ok"/>.</summary>
    /// <param name="status">The status the native call returned.</param>
    /// <param name="function">The native function's name, for the message.</param>
    /// <exception cref="SmeException">Thrown for every status except <see cref="SmeStatus.Ok"/>.</exception>
    internal static void ThrowIfFailed(int status, string function)
    {
        if (status != (int)SmeStatus.Ok)
        {
            var text = LastErrorText();
            var detail = text.Length == 0 ? string.Empty : $" {text}";
            throw new SmeException((SmeStatus)status, $"{function} failed: {(SmeStatus)status}.{detail}");
        }
    }

    /// <summary>The calling thread's last native error text; empty when there is none or it cannot be read.</summary>
    /// <returns>The text.</returns>
    internal static string LastErrorText()
    {
        Span<byte> buffer = stackalloc byte[MaxTextBytes];
        var status = NativeMethods.SmeLastError(buffer, (nuint)buffer.Length, out var length);
        return status == (int)SmeStatus.Ok ? Encoding.UTF8.GetString(buffer[..checked((int)length)]) : string.Empty;
    }
}
