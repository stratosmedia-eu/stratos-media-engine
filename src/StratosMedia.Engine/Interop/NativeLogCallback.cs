// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary>
/// <c>typedef void (*sme_log_fn)(void *user_data, int32_t level, const uint8_t *message, size_t message_len)</c>.
/// </summary>
/// <param name="userData">The value given to <c>sme_set_log_callback</c>.</param>
/// <param name="level">An <see cref="SmeLogLevel"/> value.</param>
/// <param name="message">UTF-8 text without NUL, valid only during the call.</param>
/// <param name="messageLength">Length of <paramref name="message"/> in bytes.</param>
[UnmanagedFunctionPointer(CallingConvention.Cdecl)]
internal delegate void NativeLogCallback(IntPtr userData, int level, IntPtr message, nuint messageLength);
