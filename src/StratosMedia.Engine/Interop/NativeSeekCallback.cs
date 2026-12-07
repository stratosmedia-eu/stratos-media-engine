// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary><c>typedef int32_t (*sme_seek_fn)(void *user_data, uint64_t offset)</c>.</summary>
/// <param name="userData">The value given to <c>sme_stream_create</c>.</param>
/// <param name="offset">The absolute offset to move to.</param>
/// <returns>An <see cref="SmeStatus"/> value.</returns>
[UnmanagedFunctionPointer(CallingConvention.Cdecl)]
internal delegate int NativeSeekCallback(IntPtr userData, ulong offset);
