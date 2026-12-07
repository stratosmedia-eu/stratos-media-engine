// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

/// <summary>
/// The C ABI of the native library (<c>crates/sme-ffi/include/sme.h</c>). Only this class calls into native code;
/// the public API wraps it.
/// </summary>
internal static partial class NativeMethods
{
    /// <summary>Base name of the native library: <c>libsme_native.so</c>, <c>sme_native.dll</c>, <c>libsme_native.dylib</c>.</summary>
    internal const string LibraryName = "sme_native";

    /// <summary>The ABI version this assembly was built against (<c>SME_ABI_VERSION</c>).</summary>
    internal const uint AbiVersion = 6;

    /// <summary><c>uint32_t sme_abi_version(void)</c>.</summary>
    /// <returns>The ABI version of the loaded library.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_abi_version")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial uint SmeAbiVersion();

    /// <summary><c>int32_t sme_hello(name, name_len, out, out_capacity, out_len)</c>.</summary>
    /// <param name="name">UTF-8 bytes of the name.</param>
    /// <param name="nameLength">Length of <paramref name="name"/> in bytes.</param>
    /// <param name="output">Buffer for the UTF-8 greeting.</param>
    /// <param name="outputCapacity">Length of <paramref name="output"/> in bytes.</param>
    /// <param name="outputLength">Receives the greeting's length in bytes, also when the buffer is too small.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_hello")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeHello(
        ReadOnlySpan<byte> name,
        nuint nameLength,
        Span<byte> output,
        nuint outputCapacity,
        out nuint outputLength);

    /// <summary><c>int32_t sme_last_error(out, out_capacity, out_len)</c>: this thread's last error text.</summary>
    /// <param name="output">Buffer for the UTF-8 text.</param>
    /// <param name="outputCapacity">Length of <paramref name="output"/> in bytes.</param>
    /// <param name="outputLength">Receives the text's length in bytes, also when the buffer is too small.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_last_error")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeLastError(Span<byte> output, nuint outputCapacity, out nuint outputLength);

    /// <summary><c>int32_t sme_set_log_callback(callback, user_data, min_level)</c>.</summary>
    /// <param name="callback">A <c>sme_log_fn</c> function pointer, or zero to remove the callback.</param>
    /// <param name="userData">Passed back to the callback unchanged.</param>
    /// <param name="minimumLevel">The most detailed <see cref="SmeLogLevel"/> delivered.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_set_log_callback")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeSetLogCallback(IntPtr callback, IntPtr userData, int minimumLevel);

    /// <summary><c>int32_t sme_context_create(sme_context_t **out_context)</c>.</summary>
    /// <param name="context">Receives the new context; invalid on failure.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_context_create")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeContextCreate(out SmeContextHandle context);

    /// <summary><c>int32_t sme_context_free(sme_context_t *context)</c>; called by <see cref="SmeContextHandle"/>.</summary>
    /// <param name="context">The raw handle value.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_context_free")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeContextFree(IntPtr context);

    /// <summary><c>int32_t sme_context_id(const sme_context_t *context, uint64_t *out_id)</c>.</summary>
    /// <param name="context">A live context.</param>
    /// <param name="id">Receives the context's id.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_context_id")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeContextId(SmeContextHandle context, out ulong id);

    /// <summary><c>int32_t sme_stream_create(read, seek, user_data, length, out_stream)</c>.</summary>
    /// <param name="read">A <c>sme_read_fn</c> function pointer.</param>
    /// <param name="seek">A <c>sme_seek_fn</c> function pointer, or zero for a stream that cannot seek.</param>
    /// <param name="userData">Passed back to the callbacks unchanged.</param>
    /// <param name="length">The input's length, or <c>SME_LENGTH_UNKNOWN</c>.</param>
    /// <param name="stream">Receives the new stream; invalid on failure.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_stream_create")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeStreamCreate(IntPtr read, IntPtr seek, IntPtr userData, ulong length, out SmeStreamHandle stream);

    /// <summary><c>int32_t sme_stream_cancel(const sme_stream_t *stream)</c>.</summary>
    /// <param name="stream">A live stream.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_stream_cancel")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeStreamCancel(SmeStreamHandle stream);

    /// <summary><c>int32_t sme_stream_free(sme_stream_t *stream)</c>; called by <see cref="SmeStreamHandle"/>.</summary>
    /// <param name="stream">The raw handle value.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_stream_free")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeStreamFree(IntPtr stream);

    /// <summary><c>int32_t sme_stream_read(stream, out, out_capacity, out_read)</c>.</summary>
    /// <param name="stream">A live stream.</param>
    /// <param name="output">Receives the bytes.</param>
    /// <param name="outputCapacity">Length of <paramref name="output"/> in bytes.</param>
    /// <param name="read">Receives the count; 0 at the end.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_stream_read")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeStreamRead(SmeStreamHandle stream, Span<byte> output, nuint outputCapacity, out nuint read);

    /// <summary><c>int32_t sme_probe_open(stream, out_probe, out_malformed_offset)</c>.</summary>
    /// <param name="stream">A live, seekable stream of known length.</param>
    /// <param name="probe">Receives the result handle.</param>
    /// <param name="malformedOffset">Receives the byte offset on <see cref="SmeStatus.Malformed"/>.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_open")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeOpen(SmeStreamHandle stream, out SmeProbeHandle probe, out ulong malformedOffset);

    /// <summary><c>int32_t sme_probe_open_memory(data, len, out_probe, out_malformed_offset)</c>.</summary>
    /// <param name="data">The input, read in place.</param>
    /// <param name="length">Length of <paramref name="data"/> in bytes.</param>
    /// <param name="probe">Receives the result handle.</param>
    /// <param name="malformedOffset">Receives the byte offset on <see cref="SmeStatus.Malformed"/>.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_open_memory")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeOpenMemory(
        ReadOnlySpan<byte> data,
        nuint length,
        out SmeProbeHandle probe,
        out ulong malformedOffset);

    /// <summary><c>int32_t sme_probe_free(sme_probe_t *probe)</c>; called by <see cref="SmeProbeHandle"/>.</summary>
    /// <param name="probe">The raw handle value.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_free")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeFree(IntPtr probe);

    /// <summary><c>int32_t sme_probe_format(const sme_probe_t *probe, sme_format_info_t *out_format)</c>.</summary>
    /// <param name="probe">A live probe result.</param>
    /// <param name="format">Receives the container-level facts.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_format")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeFormat(SmeProbeHandle probe, out SmeFormatInfo format);

    /// <summary><c>int32_t sme_probe_format_name(probe, out, out_capacity, out_len)</c>.</summary>
    /// <param name="probe">A live probe result.</param>
    /// <param name="output">Buffer for the UTF-8 name.</param>
    /// <param name="outputCapacity">Length of <paramref name="output"/> in bytes.</param>
    /// <param name="outputLength">Receives the name's length, also when the buffer is too small.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_format_name")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeFormatName(
        SmeProbeHandle probe,
        Span<byte> output,
        nuint outputCapacity,
        out nuint outputLength);

    /// <summary><c>int32_t sme_probe_stream_info(probe, index, out_info)</c>.</summary>
    /// <param name="probe">A live probe result.</param>
    /// <param name="index">The stream index.</param>
    /// <param name="info">Receives the stream's numbers.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_stream_info")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeStreamInfo(SmeProbeHandle probe, uint index, out SmeStreamInfo info);

    /// <summary><c>int32_t sme_probe_stream_bytes(probe, index, field, out, out_capacity, out_len)</c>.</summary>
    /// <param name="probe">A live probe result.</param>
    /// <param name="index">The stream index.</param>
    /// <param name="field">One of the <c>SME_STREAM_FIELD_*</c> values.</param>
    /// <param name="output">Buffer for the bytes.</param>
    /// <param name="outputCapacity">Length of <paramref name="output"/> in bytes.</param>
    /// <param name="outputLength">Receives the field's length, also when the buffer is too small.</param>
    /// <returns>An <see cref="SmeStatus"/> value.</returns>
    [LibraryImport(LibraryName, EntryPoint = "sme_probe_stream_bytes")]
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    internal static partial int SmeProbeStreamBytes(
        SmeProbeHandle probe,
        uint index,
        uint field,
        Span<byte> output,
        nuint outputCapacity,
        out nuint outputLength);
}
