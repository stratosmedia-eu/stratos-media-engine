#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""C ABI consistency checker (ABI-03).

Verifies consistency across:
  - C header:            crates/sme-ffi/include/sme.h
  - Rust exports:        crates/sme-ffi/src/lib.rs
  - C# P/Invoke methods: src/StratosMedia.Engine/Interop/NativeMethods.cs

Checks:
  1. ABI version: SME_ABI_VERSION in sme.h, SME_ABI_VERSION in lib.rs, and AbiVersion in NativeMethods.cs match.
  2. Constants: All #define SME_* constants in sme.h match pub const SME_* in lib.rs in name and integer value.
  3. Exported functions:
     - Function exports are present across C, Rust, and C# ([LibraryImport] EntryPoint).
     - Parameter count matches across all three.
     - C types match according to canonical type mapping:
         uint8_t*  <-> *const u8 / *mut u8 <-> ReadOnlySpan<byte> / Span<byte>
         size_t    <-> usize               <-> nuint
         int32_t   <-> i32                 <-> int
         uint32_t  <-> u32                 <-> uint
         size_t*   <-> *mut usize          <-> out nuint
         void      <-> ()                  <-> void
     - Return types match across all three.

Needs only Python 3 standard library; no build.

Usage:
  check-abi.py [repo-root]
"""
from dataclasses import dataclass
from pathlib import Path
import re
import sys


@dataclass
class FunctionSignature:
    name: str
    return_type: str
    params: list[str]


# Canonical C type mappings
C_TYPE_MAP = {
    "void": "void",
    "int8_t": "int8_t",
    "uint8_t": "uint8_t",
    "int16_t": "int16_t",
    "uint16_t": "uint16_t",
    "int32_t": "int32_t",
    "uint32_t": "uint32_t",
    "int64_t": "int64_t",
    "uint64_t": "uint64_t",
    "size_t": "size_t",
    "float": "float",
    "double": "double",
    "bool": "bool",
    "const uint8_t*": "const uint8_t*",
    "uint8_t*": "uint8_t*",
    "size_t*": "size_t*",
    "const size_t*": "const size_t*",
    "uint64_t*": "uint64_t*",
    "char*": "char*",
    "const char*": "const char*",
    "void*": "void*",
    "const void*": "const void*",
}

RUST_TYPE_MAP = {
    "()": "void",
    "void": "void",
    "i8": "int8_t",
    "u8": "uint8_t",
    "i16": "int16_t",
    "u16": "uint16_t",
    "i32": "int32_t",
    "u32": "uint32_t",
    "i64": "int64_t",
    "u64": "uint64_t",
    "usize": "size_t",
    "isize": "int64_t",
    "f32": "float",
    "f64": "double",
    "bool": "bool",
    "*const u8": "const uint8_t*",
    "*mut u8": "uint8_t*",
    "*mut usize": "size_t*",
    "*const usize": "const size_t*",
    "*mut u64": "uint64_t*",
    "*const c_char": "const char*",
    "*mut c_char": "char*",
    "*const c_void": "const void*",
    "*mut c_void": "void*",
}

CSHARP_TYPE_MAP = {
    "void": "void",
    "sbyte": "int8_t",
    "byte": "uint8_t",
    "short": "int16_t",
    "ushort": "uint16_t",
    "int": "int32_t",
    "uint": "uint32_t",
    "long": "int64_t",
    "ulong": "uint64_t",
    "nuint": "size_t",
    "nint": "int64_t",
    "float": "float",
    "double": "double",
    "bool": "bool",
    "ReadOnlySpan<byte>": "const uint8_t*",
    "Span<byte>": "uint8_t*",
    "out nuint": "size_t*",
    "ref nuint": "size_t*",
    "in nuint": "const size_t*",
    "out ulong": "uint64_t*",
    "IntPtr": "void*",
    "void*": "void*",
    "byte*": "uint8_t*",
}


def canonical_c_type(raw_type: str) -> str:
    t = " ".join(raw_type.split())
    t = re.sub(r"\s*\*\s*", "*", t)
    # Handle 'uint8_t const*' -> 'const uint8_t*'
    t = re.sub(r"\b(\w+)\s+const\*", r"const \1*", t)
    # SME's own types by name (ABI-01/02): handles and structs `sme_<thing>_t*` (const or not; `**` for an
    # out-parameter handle) and callbacks `sme_<thing>_fn`.
    m = re.fullmatch(r"(?:const )?(sme_\w+_t\*+|sme_\w+_fn)", t)
    if m:
        return m.group(1)
    return C_TYPE_MAP.get(t, f"unknown_c:{t}")


def canonical_rust_type(raw_type: str) -> str:
    t = " ".join(raw_type.split())
    t = re.sub(r"\*\s*const", "*const", t)
    t = re.sub(r"\*\s*mut", "*mut", t)
    t = re.sub(r"\s+", " ", t)
    # SME's own types: `*mut SmeContext` / `*const SmeContext` → sme_context_t*, `*mut *mut SmeContext` →
    # sme_context_t**, `Option<SmeLogFn>` → sme_log_fn.
    m = re.fullmatch(r"\*(?:const|mut) (Sme\w+)", t)
    if m:
        return snake_c_name(m.group(1)) + "_t*"
    m = re.fullmatch(r"\*mut \*mut (Sme\w+)", t)
    if m:
        return snake_c_name(m.group(1)) + "_t**"
    m = re.fullmatch(r"Option<(Sme\w+)Fn>", t)
    if m:
        return snake_c_name(m.group(1)) + "_fn"
    return RUST_TYPE_MAP.get(t, f"unknown_rust:{t}")


def canonical_csharp_type(raw_type: str) -> str:
    t = " ".join(raw_type.split())
    t = re.sub(r"\s*<\s*", "<", t)
    t = re.sub(r"\s*>\s*", ">", t)
    t = re.sub(r"\s*,\s*", ", ", t)
    # SME's own types: a SafeHandle `SmeContextHandle` → sme_context_t*, `out SmeContextHandle` → sme_context_t**,
    # a blittable struct `out SmeProbeInfo` → sme_probe_info_t*.
    m = re.fullmatch(r"(out )?(Sme\w+)Handle", t)
    if m:
        return snake_c_name(m.group(2)) + ("_t**" if m.group(1) else "_t*")
    m = re.fullmatch(r"out (Sme\w+)", t)
    if m:
        return snake_c_name(m.group(1)) + "_t*"
    return CSHARP_TYPE_MAP.get(t, f"unknown_cs:{t}")


def snake_c_name(rust_name: str) -> str:
    """`SmeProbeInfo` → `sme_probe_info`."""
    return re.sub(r"(?<!^)([A-Z])", r"_\1", rust_name).lower()


def csharp_matches(c_canon: str, cs_canon: str) -> bool:
    """C# passes a raw pointer as IntPtr ("void*") where C has a handle (a SafeHandle's ReleaseHandle calls the free
    function with the raw value) or a callback (from Marshal.GetFunctionPointerForDelegate)."""
    return cs_canon == c_canon or (cs_canon == "void*" and re.fullmatch(r"sme_\w+_(t\*|fn)", c_canon) is not None)


def split_top_level(s: str, delim: str = ",") -> list[str]:
    parts = []
    current = []
    angle_depth = 0
    paren_depth = 0
    for char in s:
        if char == "<":
            angle_depth += 1
        elif char == ">":
            if angle_depth > 0:
                angle_depth -= 1
        elif char == "(":
            paren_depth += 1
        elif char == ")":
            if paren_depth > 0:
                paren_depth -= 1

        if char == delim and angle_depth == 0 and paren_depth == 0:
            parts.append("".join(current).strip())
            current = []
        else:
            current.append(char)
    if current:
        parts.append("".join(current).strip())
    return [p for p in parts if p]


def strip_c_comments(text: str) -> str:
    text = re.sub(r"//.*$", "", text, flags=re.MULTILINE)
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.DOTALL)
    return text


def parse_c_param(p: str) -> str:
    p = p.strip()
    if not p:
        return ""
    if p.endswith("*"):
        return re.sub(r"\s*\*\s*", "*", p)
    parts = p.split()
    if len(parts) == 1:
        return parts[0]
    last = parts[-1]
    if last.startswith("*"):
        num_stars = len(last) - len(last.lstrip("*"))
        type_str = " ".join(parts[:-1]) + ("*" * num_stars)
        return re.sub(r"\s*\*\s*", "*", type_str)
    type_str = " ".join(parts[:-1])
    return re.sub(r"\s*\*\s*", "*", type_str)


def parse_c_header(text: str) -> tuple[dict[str, int], dict[str, FunctionSignature]]:
    constants: dict[str, int] = {}
    functions: dict[str, FunctionSignature] = {}

    # Extract #define SME_* constants
    for m in re.finditer(r"^[ \t]*#[ \t]*define[ \t]+(SME_\w+)(?:[ \t]+(.+?))?[ \t]*$", text, re.MULTILINE):
        name = m.group(1)
        val_str = m.group(2)
        if not val_str:
            continue
        val_str = re.sub(r"//.*$", "", val_str)
        val_str = re.sub(r"/\*.*?\*/", "", val_str)
        val_str = val_str.strip("() \t")
        try:
            val = int(val_str, 0)
            constants[name] = val
        except ValueError:
            pass

    # Strip comments and preprocessor lines for function prototype parsing
    clean_text = strip_c_comments(text)
    clean_text = re.sub(r"^[ \t]*#.*$", "", clean_text, flags=re.MULTILINE)

    proto_re = re.compile(r"([a-zA-Z0-9_* \t\n]+?)\s*([a-zA-Z0-9_]+)\s*\(([^)]*)\)\s*;", re.DOTALL)
    for m in proto_re.finditer(clean_text):
        raw_ret = " ".join(m.group(1).split())
        name = m.group(2)
        params_str = m.group(3).strip()

        # Filter out typedefs or non-function constructs
        if "typedef" in raw_ret:
            continue

        params: list[str] = []
        if params_str and params_str != "void":
            for p in split_top_level(params_str, ","):
                p_ty = parse_c_param(p)
                if p_ty:
                    params.append(p_ty)

        functions[name] = FunctionSignature(name=name, return_type=raw_ret, params=params)

    return constants, functions


def parse_rust(text: str) -> tuple[dict[str, int], dict[str, FunctionSignature]]:
    constants: dict[str, int] = {}
    functions: dict[str, FunctionSignature] = {}

    clean_text = strip_c_comments(text)

    # Extract pub const SME_* constants
    const_re = re.compile(r"\bpub\s+const\s+(SME_\w+)\s*:\s*\w+\s*=\s*([^;]+);")
    for m in const_re.finditer(clean_text):
        name = m.group(1)
        val_str = m.group(2).strip("() \t")
        try:
            val = int(val_str, 0)
            constants[name] = val
        except ValueError:
            pass

    # Extract exported extern "C" functions with no_mangle attribute
    fn_re = re.compile(
        r"((?:#\[[^\]]+\]\s*)+)"
        r"pub\s+(?:unsafe\s+)?extern\s+\"C\"\s+fn\s+(\w+)\s*\((.*?)\)(?:\s*->\s*([^{;]+))?",
        re.DOTALL
    )
    for m in fn_re.finditer(clean_text):
        attrs = m.group(1)
        if "no_mangle" not in attrs:
            continue
        name = m.group(2)
        params_raw = m.group(3).strip()
        ret_raw = (m.group(4) or "()").strip()

        params: list[str] = []
        if params_raw:
            for p in split_top_level(params_raw, ","):
                if ":" in p:
                    _, p_ty = p.split(":", 1)
                    params.append(p_ty.strip())

        functions[name] = FunctionSignature(name=name, return_type=ret_raw, params=params)

    return constants, functions


def parse_csharp(text: str) -> tuple[int | None, dict[str, int], dict[str, FunctionSignature]]:
    abi_version: int | None = None
    constants: dict[str, int] = {}
    functions: dict[str, FunctionSignature] = {}

    clean_text = strip_c_comments(text)

    # Extract AbiVersion
    abi_re = re.search(r"\bconst\s+(?:uint|int|nuint)\s+AbiVersion\s*=\s*([^;]+);", clean_text)
    if abi_re:
        try:
            abi_version = int(abi_re.group(1).strip("() \t"), 0)
        except ValueError:
            pass

    # Extract other SME_* constants if present
    const_re = re.compile(r"\bconst\s+\w+\s+(SME_\w+)\s*=\s*([^;]+);")
    for m in const_re.finditer(clean_text):
        name = m.group(1)
        val_str = m.group(2).strip("() \t")
        try:
            constants[name] = int(val_str, 0)
        except ValueError:
            pass

    # Extract [LibraryImport] methods
    method_re = re.compile(
        r"\[\s*LibraryImport\s*\((.*?)\)\s*\]\s*"
        r"(?:\[[^\]]+\]\s*)*"
        r"(?:(?:public|internal|private|protected|static|partial|unsafe)\s+)+(\S+)\s+(\w+)\s*\((.*?)\)\s*;",
        re.DOTALL
    )
    for m in method_re.finditer(clean_text):
        lib_args = m.group(1)
        ret_type = m.group(2)
        cs_name = m.group(3)
        params_raw = m.group(4).strip()

        ep_match = re.search(r"EntryPoint\s*=\s*\"([^\"]+)\"", lib_args)
        entry_point = ep_match.group(1) if ep_match else cs_name

        params: list[str] = []
        if params_raw:
            for p in split_top_level(params_raw, ","):
                # Strip any parameter attributes like [In], [Out]
                p = re.sub(r"\[.*?\]", "", p).strip()
                tokens = p.split()
                if len(tokens) >= 2:
                    p_ty = " ".join(tokens[:-1])
                    params.append(p_ty)
                elif len(tokens) == 1:
                    params.append(tokens[0])

        functions[entry_point] = FunctionSignature(name=entry_point, return_type=ret_type, params=params)

    return abi_version, constants, functions


def check_sources(
    c_header_text: str,
    rust_text: str,
    csharp_text: str,
) -> list[str]:
    errors: list[str] = []

    c_constants, c_funcs = parse_c_header(c_header_text)
    rust_constants, rust_funcs = parse_rust(rust_text)
    cs_abi_version, cs_constants, cs_funcs = parse_csharp(csharp_text)

    # 1. ABI Version check
    c_abi = c_constants.get("SME_ABI_VERSION")
    rust_abi = rust_constants.get("SME_ABI_VERSION")

    if c_abi is None:
        errors.append("SME_ABI_VERSION is missing in C header (sme.h)")
    if rust_abi is None:
        errors.append("SME_ABI_VERSION is missing in Rust (lib.rs)")
    if cs_abi_version is None:
        errors.append("AbiVersion is missing in C# (NativeMethods.cs)")

    if c_abi is not None and rust_abi is not None and cs_abi_version is not None:
        if not (c_abi == rust_abi == cs_abi_version):
            errors.append(
                f"ABI version mismatch: C SME_ABI_VERSION={c_abi}, "
                f"Rust SME_ABI_VERSION={rust_abi}, C# AbiVersion={cs_abi_version}"
            )

    # 2. SME_* Constants check between C and Rust
    all_const_names = sorted(set(c_constants.keys()) | set(rust_constants.keys()))
    for name in all_const_names:
        if name not in c_constants:
            errors.append(f"constant '{name}' is defined in Rust (lib.rs) but missing in C header (sme.h)")
        elif name not in rust_constants:
            errors.append(f"constant '{name}' is defined in C header (sme.h) but missing in Rust (lib.rs)")
        else:
            if c_constants[name] != rust_constants[name]:
                errors.append(
                    f"constant '{name}' value mismatch: C={c_constants[name]}, Rust={rust_constants[name]}"
                )

    # Check C# constants if defined
    for name, cs_val in cs_constants.items():
        if name in c_constants and cs_val != c_constants[name]:
            errors.append(f"constant '{name}' value mismatch: C={c_constants[name]}, C#={cs_val}")

    # 3. Exported Functions check
    all_funcs = sorted(set(c_funcs.keys()) | set(rust_funcs.keys()) | set(cs_funcs.keys()))
    for fn in all_funcs:
        in_c = fn in c_funcs
        in_rust = fn in rust_funcs
        in_cs = fn in cs_funcs

        if not in_c:
            errors.append(f"function '{fn}' is missing in C header (sme.h)")
        if not in_rust:
            errors.append(f"function '{fn}' is missing in Rust exports (lib.rs)")
        if not in_cs:
            errors.append(f"function '{fn}' is missing in C# (NativeMethods.cs)")

        if in_c and in_rust and in_cs:
            c_f = c_funcs[fn]
            r_f = rust_funcs[fn]
            cs_f = cs_funcs[fn]

            c_ret_canon = canonical_c_type(c_f.return_type)
            r_ret_canon = canonical_rust_type(r_f.return_type)
            cs_ret_canon = canonical_csharp_type(cs_f.return_type)

            if not (c_ret_canon == r_ret_canon and csharp_matches(c_ret_canon, cs_ret_canon)):
                errors.append(
                    f"function '{fn}' return type mismatch: "
                    f"C='{c_f.return_type}' ({c_ret_canon}), "
                    f"Rust='{r_f.return_type}' ({r_ret_canon}), "
                    f"C#='{cs_f.return_type}' ({cs_ret_canon})"
                )

            c_p_len = len(c_f.params)
            r_p_len = len(r_f.params)
            cs_p_len = len(cs_f.params)

            if not (c_p_len == r_p_len == cs_p_len):
                errors.append(
                    f"function '{fn}' parameter count mismatch: "
                    f"C has {c_p_len}, Rust has {r_p_len}, C# has {cs_p_len}"
                )
            else:
                for idx in range(c_p_len):
                    c_p = c_f.params[idx]
                    r_p = r_f.params[idx]
                    cs_p = cs_f.params[idx]

                    c_canon = canonical_c_type(c_p)
                    r_canon = canonical_rust_type(r_p)
                    cs_canon = canonical_csharp_type(cs_p)

                    if not (c_canon == r_canon and csharp_matches(c_canon, cs_canon)):
                        errors.append(
                            f"function '{fn}' parameter {idx + 1} type mismatch: "
                            f"C='{c_p}' ({c_canon}), "
                            f"Rust='{r_p}' ({r_canon}), "
                            f"C#='{cs_p}' ({cs_canon})"
                        )

    return errors


def check_files(c_header_path: Path, rust_path: Path, csharp_path: Path) -> list[str]:
    errors: list[str] = []
    if not c_header_path.is_file():
        errors.append(f"C header not found: {c_header_path}")
    if not rust_path.is_file():
        errors.append(f"Rust file not found: {rust_path}")
    if not csharp_path.is_file():
        errors.append(f"C# file not found: {csharp_path}")

    if errors:
        return errors

    c_text = c_header_path.read_text(encoding="utf-8")
    rust_text = rust_path.read_text(encoding="utf-8")
    cs_text = csharp_path.read_text(encoding="utf-8")

    return check_sources(c_text, rust_text, cs_text)


def check(repo_root: Path) -> list[str]:
    c_header_path = repo_root / "crates/sme-ffi/include/sme.h"
    rust_path = repo_root / "crates/sme-ffi/src/lib.rs"
    csharp_path = repo_root / "src/StratosMedia.Engine/Interop/NativeMethods.cs"
    return check_files(c_header_path, rust_path, csharp_path)


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    errors = check(root)
    for e in errors:
        print(f"ERROR: {e}")
    print(f"check-abi: {'FAILED, ' + str(len(errors)) + ' problem(s)' if errors else 'OK'}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
