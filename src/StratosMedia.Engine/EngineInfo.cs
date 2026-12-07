// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Buffers;
using System.Text;
using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine;

/// <summary>
/// Information about the loaded native engine. For now it only proves the chain from C# through the C ABI to Rust;
/// the media API follows the epics after MENG-R1.
/// </summary>
public static class EngineInfo
{
    private const int StackBufferSize = 256;

    /// <summary>The ABI version of the loaded native library.</summary>
    /// <exception cref="DllNotFoundException">Thrown when the native library is not installed for this platform.</exception>
    public static uint NativeAbiVersion => NativeMethods.SmeAbiVersion();

    /// <summary>Whether the loaded native library has the ABI version this assembly was built against.</summary>
    /// <exception cref="DllNotFoundException">Thrown when the native library is not installed for this platform.</exception>
    public static bool IsNativeCompatible => NativeAbiVersion == NativeMethods.AbiVersion;

    /// <summary>Returns the native engine's greeting for <paramref name="name"/>.</summary>
    /// <param name="name">Who to greet; an empty string greets "world".</param>
    /// <returns>The greeting, for example <c>Hello, Stratos, from Stratos Media Engine 0.1.0</c>.</returns>
    /// <exception cref="ArgumentNullException">Thrown when <paramref name="name"/> is <see langword="null"/>.</exception>
    /// <exception cref="SmeException">Thrown when the native library has another ABI version or reports an error.</exception>
    public static string Hello(string name)
    {
        ArgumentNullException.ThrowIfNull(name);
        EnsureCompatible();

        var nameBytes = Encoding.UTF8.GetBytes(name);
        Span<byte> stackBuffer = stackalloc byte[StackBufferSize];
        var status = Call(nameBytes, stackBuffer, out var length);
        if (status == SmeStatus.Ok)
        {
            return Encoding.UTF8.GetString(stackBuffer[..length]);
        }

        if (status != SmeStatus.BufferTooSmall)
        {
            throw new SmeException(status, $"sme_hello failed: {status}.");
        }

        var rented = ArrayPool<byte>.Shared.Rent(length);
        try
        {
            status = Call(nameBytes, rented, out length);
            return status == SmeStatus.Ok
                ? Encoding.UTF8.GetString(rented, 0, length)
                : throw new SmeException(status, $"sme_hello failed: {status}.");
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(rented);
        }
    }

    private static SmeStatus Call(ReadOnlySpan<byte> name, Span<byte> output, out int length)
    {
        var status = (SmeStatus)NativeMethods.SmeHello(name, (nuint)name.Length, output, (nuint)output.Length, out var nativeLength);
        length = checked((int)nativeLength);
        return status;
    }

    private static void EnsureCompatible()
    {
        var loaded = NativeAbiVersion;
        if (loaded != NativeMethods.AbiVersion)
        {
            throw new SmeException(
                SmeStatus.Internal,
                $"The native library has ABI version {loaded}, this assembly needs {NativeMethods.AbiVersion}.");
        }
    }
}
