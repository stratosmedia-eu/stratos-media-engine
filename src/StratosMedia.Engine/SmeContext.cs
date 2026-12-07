// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine;

/// <summary>
/// An engine context: the native object later probe and remux calls run in (ABI-01). Dispose it when done; a context
/// that is not disposed is freed by the finalizer.
/// </summary>
public sealed class SmeContext : IDisposable
{
    private readonly SmeContextHandle _handle;

    private SmeContext(SmeContextHandle handle, ulong id)
    {
        _handle = handle;
        Id = id;
    }

    /// <summary>The context's id, unique in this process and never reused; it appears in the engine's log messages.</summary>
    public ulong Id { get; }

    /// <summary>Creates a context.</summary>
    /// <returns>The new context.</returns>
    /// <exception cref="SmeException">Thrown when the native library fails or has another ABI version.</exception>
    /// <exception cref="DllNotFoundException">Thrown when the native library is not installed for this platform.</exception>
    public static SmeContext Create()
    {
        if (!EngineInfo.IsNativeCompatible)
        {
            throw new SmeException(
                SmeStatus.Internal,
                $"The native library has ABI version {EngineInfo.NativeAbiVersion}, this assembly needs {NativeMethods.AbiVersion}.");
        }

        NativeError.ThrowIfFailed(NativeMethods.SmeContextCreate(out var handle), "sme_context_create");
        try
        {
            NativeError.ThrowIfFailed(NativeMethods.SmeContextId(handle, out var id), "sme_context_id");
            return new SmeContext(handle, id);
        }
        catch
        {
            handle.Dispose();
            throw;
        }
    }

    /// <summary>Frees the native context. Calling it again does nothing.</summary>
    public void Dispose() => _handle.Dispose();
}
