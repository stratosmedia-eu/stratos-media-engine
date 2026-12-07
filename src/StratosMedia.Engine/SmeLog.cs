// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;
using StratosMedia.Engine.Interop;

namespace StratosMedia.Engine;

/// <summary>Routes the native engine's log messages to a .NET handler (ABI-01).</summary>
public static class SmeLog
{
    // One trampoline for the whole process, alive as long as the type: the native side may call it until
    // sme_set_log_callback returns, so it is never collected. The handler behind it is swapped instead.
    private static readonly NativeLogCallback Trampoline = OnNativeMessage;
    private static readonly IntPtr TrampolinePointer = Marshal.GetFunctionPointerForDelegate(Trampoline);
    private static readonly Lock Gate = new();
    private static volatile SmeLogHandler? s_handler;
    private static Exception? s_lastHandlerException;

    /// <summary>
    /// The last exception a handler threw (it cannot propagate into native code, so it is kept here for diagnostics);
    /// <see langword="null"/> when none has.
    /// </summary>
    internal static Exception? LastHandlerException => Volatile.Read(ref s_lastHandlerException);

    /// <summary>Sets the handler for engine log messages, or removes it with <see langword="null"/>.</summary>
    /// <param name="handler">Receives each message at <paramref name="minimumLevel"/> or more important.</param>
    /// <param name="minimumLevel">The most detailed level delivered.</param>
    /// <exception cref="ArgumentOutOfRangeException">Thrown when <paramref name="minimumLevel"/> is not defined.</exception>
    /// <exception cref="SmeException">Thrown when the native library refuses the callback.</exception>
    public static void SetHandler(SmeLogHandler? handler, SmeLogLevel minimumLevel = SmeLogLevel.Info)
    {
        if (!Enum.IsDefined(minimumLevel))
        {
            throw new ArgumentOutOfRangeException(nameof(minimumLevel), minimumLevel, "Not a defined log level.");
        }

        lock (Gate)
        {
            if (handler is null)
            {
                // Remove first: when it returns no native call is in flight, so dropping the handler is safe.
                NativeError.ThrowIfFailed(NativeMethods.SmeSetLogCallback(IntPtr.Zero, IntPtr.Zero, 0), "sme_set_log_callback");
                s_handler = null;
                return;
            }

            s_handler = handler;
            NativeError.ThrowIfFailed(
                NativeMethods.SmeSetLogCallback(TrampolinePointer, IntPtr.Zero, (int)minimumLevel),
                "sme_set_log_callback");
        }
    }

    private static void OnNativeMessage(IntPtr userData, int level, IntPtr message, nuint messageLength)
    {
        // Nothing may unwind into native code (sme.h): every exception stops here.
        try
        {
            var handler = s_handler;
            if (handler is null)
            {
                return;
            }

            var text = Marshal.PtrToStringUTF8(message, checked((int)messageLength));
            handler((SmeLogLevel)level, text);
        }
        catch (Exception ex)
        {
            Volatile.Write(ref s_lastHandlerException, ex);
        }
    }
}
