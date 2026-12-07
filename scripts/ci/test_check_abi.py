#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for check-abi.py (ABI-03). Run: python3 -I scripts/ci/test_check_abi.py"""
import importlib.util
from pathlib import Path
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location("check_abi", Path(__file__).with_name("check-abi.py"))
check_abi = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check_abi)

C_HEADER_TEMPLATE = """// SPDX-License-Identifier: LGPL-2.1-or-later
#ifndef SME_H
#define SME_H

#include <stddef.h>
#include <stdint.h>

#define SME_ABI_VERSION {abi_ver}
#define SME_OK 0
#define SME_ERR_INVALID_ARGUMENT 1
#define SME_ERR_BUFFER_TOO_SMALL 2
#define SME_ERR_INTERNAL 3
{extra_c_constants}

uint32_t sme_abi_version(void);
{hello_c_sig}
{extra_c_funcs}

#endif
"""

RUST_TEMPLATE = """// SPDX-License-Identifier: LGPL-2.1-or-later
pub const SME_ABI_VERSION: u32 = {abi_ver};
pub const SME_OK: i32 = 0;
pub const SME_ERR_INVALID_ARGUMENT: i32 = 1;
pub const SME_ERR_BUFFER_TOO_SMALL: i32 = 2;
pub const SME_ERR_INTERNAL: i32 = 3;
{extra_rust_constants}

#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn sme_abi_version() -> u32 {{
    SME_ABI_VERSION
}}

{hello_rust_sig}
{extra_rust_funcs}
"""

CSHARP_TEMPLATE = """// SPDX-License-Identifier: LGPL-2.1-or-later
using System.Runtime.InteropServices;

namespace StratosMedia.Engine.Interop;

internal static partial class NativeMethods
{{
    internal const uint AbiVersion = {abi_ver};

    [LibraryImport("sme_native", EntryPoint = "sme_abi_version")]
    internal static partial uint SmeAbiVersion();

    {hello_cs_sig}
    {extra_cs_funcs}
}}
"""

DEFAULT_C_HELLO = (
    "int32_t sme_hello(const uint8_t *name, size_t name_len, uint8_t *out, size_t out_capacity, size_t *out_len);"
)
DEFAULT_RUST_HELLO = """#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_hello(
    name: *const u8,
    name_len: usize,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32 {
    0
}"""
DEFAULT_CS_HELLO = """[LibraryImport("sme_native", EntryPoint = "sme_hello")]
    internal static partial int SmeHello(
        ReadOnlySpan<byte> name,
        nuint nameLength,
        Span<byte> output,
        nuint outputCapacity,
        out nuint outputLength);"""


class CheckAbiTests(unittest.TestCase):
    def make_sources(
        self,
        c_abi=1,
        rust_abi=1,
        cs_abi=1,
        extra_c_constants="",
        extra_rust_constants="",
        hello_c=DEFAULT_C_HELLO,
        hello_rust=DEFAULT_RUST_HELLO,
        hello_cs=DEFAULT_CS_HELLO,
        extra_c_funcs="",
        extra_rust_funcs="",
        extra_cs_funcs="",
    ):
        c_src = C_HEADER_TEMPLATE.format(
            abi_ver=c_abi,
            extra_c_constants=extra_c_constants,
            hello_c_sig=hello_c,
            extra_c_funcs=extra_c_funcs,
        )
        rust_src = RUST_TEMPLATE.format(
            abi_ver=rust_abi,
            extra_rust_constants=extra_rust_constants,
            hello_rust_sig=hello_rust,
            extra_rust_funcs=extra_rust_funcs,
        )
        cs_src = CSHARP_TEMPLATE.format(
            abi_ver=cs_abi,
            hello_cs_sig=hello_cs,
            extra_cs_funcs=extra_cs_funcs,
        )
        return c_src, rust_src, cs_src

    def test_today_tree_passes(self):
        repo_root = Path(__file__).resolve().parent.parent.parent
        errors = check_abi.check(repo_root)
        self.assertEqual(errors, [])

    def test_valid_custom_sources_pass(self):
        c_src, rust_src, cs_src = self.make_sources()
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertEqual(errors, [])

    def test_handle_and_callback_types_pass(self):
        c_src, rust_src, cs_src = self.make_sources(
            extra_c_funcs=(
                "int32_t sme_context_create(sme_context_t **out_context);\n"
                "int32_t sme_context_free(sme_context_t *context);\n"
                "int32_t sme_context_id(const sme_context_t *context, uint64_t *out_id);\n"
                "int32_t sme_set_log_callback(sme_log_fn callback, void *user_data, int32_t min_level);"
            ),
            extra_rust_funcs="""#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_context_create(out_context: *mut *mut SmeContext) -> i32 { 0 }
#[unsafe(no_mangle)]
pub extern "C" fn sme_context_free(context: *mut SmeContext) -> i32 { 0 }
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_context_id(context: *const SmeContext, out_id: *mut u64) -> i32 { 0 }
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_set_log_callback(callback: Option<SmeLogFn>, user_data: *mut c_void, min_level: i32) -> i32 { 0 }""",
            extra_cs_funcs="""[LibraryImport("sme_native", EntryPoint = "sme_context_create")]
    internal static partial int SmeContextCreate(out SmeContextHandle context);
    [LibraryImport("sme_native", EntryPoint = "sme_context_free")]
    internal static partial int SmeContextFree(IntPtr context);
    [LibraryImport("sme_native", EntryPoint = "sme_context_id")]
    internal static partial int SmeContextId(SmeContextHandle context, out ulong id);
    [LibraryImport("sme_native", EntryPoint = "sme_set_log_callback")]
    internal static partial int SmeSetLogCallback(IntPtr callback, IntPtr userData, int minimumLevel);""",
        )
        self.assertEqual(check_abi.check_sources(c_src, rust_src, cs_src), [])

    def test_handle_vs_size_mismatch_fails(self):
        c_src, rust_src, cs_src = self.make_sources(
            extra_c_funcs="int32_t sme_context_free(sme_context_t *context);",
            extra_rust_funcs="""#[unsafe(no_mangle)]
pub extern "C" fn sme_context_free(context: usize) -> i32 { 0 }""",
            extra_cs_funcs="""[LibraryImport("sme_native", EntryPoint = "sme_context_free")]
    internal static partial int SmeContextFree(SmeContextHandle context);""",
        )
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("sme_context_free" in e and "parameter 1" in e for e in errors), errors)

    def test_handle_of_other_type_fails(self):
        c_src, rust_src, cs_src = self.make_sources(
            extra_c_funcs="int32_t sme_stream_cancel(const sme_stream_t *stream);",
            extra_rust_funcs="""#[unsafe(no_mangle)]
pub extern "C" fn sme_stream_cancel(stream: *const SmeContext) -> i32 { 0 }""",
            extra_cs_funcs="""[LibraryImport("sme_native", EntryPoint = "sme_stream_cancel")]
    internal static partial int SmeStreamCancel(SmeStreamHandle stream);""",
        )
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("sme_stream_cancel" in e and "sme_context_t*" in e for e in errors), errors)

    def test_abi_version_mismatch(self):
        c_src, rust_src, cs_src = self.make_sources(c_abi=1, rust_abi=1, cs_abi=2)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("ABI version mismatch" in e for e in errors), errors)

        c_src, rust_src, cs_src = self.make_sources(c_abi=2, rust_abi=1, cs_abi=1)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("ABI version mismatch" in e for e in errors), errors)

        c_src, rust_src, cs_src = self.make_sources(c_abi=1, rust_abi=2, cs_abi=1)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("ABI version mismatch" in e for e in errors), errors)

    def test_abi_version_missing(self):
        c_src, rust_src, cs_src = self.make_sources()
        c_src_no_ver = c_src.replace("#define SME_ABI_VERSION 1", "")
        errors = check_abi.check_sources(c_src_no_ver, rust_src, cs_src)
        self.assertTrue(any("SME_ABI_VERSION is missing in C header" in e for e in errors), errors)

        rust_src_no_ver = rust_src.replace("pub const SME_ABI_VERSION: u32 = 1;", "")
        errors = check_abi.check_sources(c_src, rust_src_no_ver, cs_src)
        self.assertTrue(any("SME_ABI_VERSION is missing in Rust" in e for e in errors), errors)

        cs_src_no_ver = cs_src.replace("internal const uint AbiVersion = 1;", "")
        errors = check_abi.check_sources(c_src, rust_src, cs_src_no_ver)
        self.assertTrue(any("AbiVersion is missing in C#" in e for e in errors), errors)

    def test_constant_missing_in_rust(self):
        c_src, rust_src, cs_src = self.make_sources(extra_c_constants="#define SME_ERR_CUSTOM 42")
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("constant 'SME_ERR_CUSTOM' is defined in C header (sme.h) but missing in Rust" in e for e in errors), errors)

    def test_constant_missing_in_c(self):
        c_src, rust_src, cs_src = self.make_sources(extra_rust_constants="pub const SME_ERR_CUSTOM: i32 = 42;")
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("constant 'SME_ERR_CUSTOM' is defined in Rust (lib.rs) but missing in C header" in e for e in errors), errors)

    def test_constant_value_mismatch(self):
        c_src, rust_src, cs_src = self.make_sources(
            extra_c_constants="#define SME_ERR_CUSTOM 42",
            extra_rust_constants="pub const SME_ERR_CUSTOM: i32 = 99;",
        )
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("constant 'SME_ERR_CUSTOM' value mismatch: C=42, Rust=99" in e for e in errors), errors)

    def test_function_missing_in_c(self):
        c_src, rust_src, cs_src = self.make_sources(hello_c="")
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("function 'sme_hello' is missing in C header" in e for e in errors), errors)

    def test_function_missing_in_rust(self):
        c_src, rust_src, cs_src = self.make_sources(hello_rust="")
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("function 'sme_hello' is missing in Rust exports" in e for e in errors), errors)

    def test_function_missing_in_csharp(self):
        c_src, rust_src, cs_src = self.make_sources(hello_cs="")
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("function 'sme_hello' is missing in C#" in e for e in errors), errors)

    def test_function_parameter_count_mismatch(self):
        # 4 params in C instead of 5
        c_bad = "int32_t sme_hello(const uint8_t *name, size_t name_len, uint8_t *out, size_t out_capacity);"
        c_src, rust_src, cs_src = self.make_sources(hello_c=c_bad)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("parameter count mismatch: C has 4, Rust has 5, C# has 5" in e for e in errors), errors)

    def test_function_parameter_type_mismatch_span(self):
        # C# uses Span<byte> (mut) instead of ReadOnlySpan<byte> (const)
        cs_bad = """[LibraryImport("sme_native", EntryPoint = "sme_hello")]
        internal static partial int SmeHello(
            Span<byte> name,
            nuint nameLength,
            Span<byte> output,
            nuint outputCapacity,
            out nuint outputLength);"""
        c_src, rust_src, cs_src = self.make_sources(hello_cs=cs_bad)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("parameter 1 type mismatch" in e and "Span<byte>" in e for e in errors), errors)

    def test_function_parameter_type_mismatch_int(self):
        # C has uint32_t instead of size_t for param 2
        c_bad = "int32_t sme_hello(const uint8_t *name, uint32_t name_len, uint8_t *out, size_t out_capacity, size_t *out_len);"
        c_src, rust_src, cs_src = self.make_sources(hello_c=c_bad)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("parameter 2 type mismatch" in e and "uint32_t" in e for e in errors), errors)

    def test_function_parameter_type_mismatch_out(self):
        # C# has nuint instead of out nuint for param 5
        cs_bad = """[LibraryImport("sme_native", EntryPoint = "sme_hello")]
        internal static partial int SmeHello(
            ReadOnlySpan<byte> name,
            nuint nameLength,
            Span<byte> output,
            nuint outputCapacity,
            nuint outputLength);"""
        c_src, rust_src, cs_src = self.make_sources(hello_cs=cs_bad)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("parameter 5 type mismatch" in e and "nuint" in e for e in errors), errors)

    def test_function_return_type_mismatch(self):
        # Rust returns u32 instead of i32
        rust_bad = """#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sme_hello(
    name: *const u8,
    name_len: usize,
    out: *mut u8,
    out_capacity: usize,
    out_len: *mut usize,
) -> u32 {
    0
}"""
        c_src, rust_src, cs_src = self.make_sources(hello_rust=rust_bad)
        errors = check_abi.check_sources(c_src, rust_src, cs_src)
        self.assertTrue(any("return type mismatch" in e and "u32" in e for e in errors), errors)

    def test_files_on_disk(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            c_path = root / "sme.h"
            rust_path = root / "lib.rs"
            cs_path = root / "NativeMethods.cs"

            c_src, rust_src, cs_src = self.make_sources()
            c_path.write_text(c_src, encoding="utf-8")
            rust_path.write_text(rust_src, encoding="utf-8")
            cs_path.write_text(cs_src, encoding="utf-8")

            errors = check_abi.check_files(c_path, rust_path, cs_path)
            self.assertEqual(errors, [])

    def test_missing_file_reports_error(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            c_path = root / "nonexistent.h"
            rust_path = root / "nonexistent.rs"
            cs_path = root / "nonexistent.cs"
            errors = check_abi.check_files(c_path, rust_path, cs_path)
            self.assertEqual(len(errors), 3)


if __name__ == "__main__":
    unittest.main()
