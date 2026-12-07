// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary><c>typedef int32_t (*sme_read_fn)(void *user_data, uint8_t *buffer, size_t capacity, size_t *out_read)</c>.</summary>
/// <param name="userData">The value given to <c>sme_stream_create</c>.</param>
/// <param name="buffer">Native buffer to fill, valid only during the call.</param>
/// <param name="capacity">Length of <paramref name="buffer"/> in bytes.</param>
/// <param name="read">Native <c>size_t *</c> that receives the count (0 at the end).</param>
/// <returns>An <see cref="SmeStatus"/> value.</returns>
[UnmanagedFunctionPointer(CallingConvention.Cdecl)]
internal delegate int NativeReadCallback(IntPtr userData, IntPtr buffer, nuint capacity, IntPtr read);
