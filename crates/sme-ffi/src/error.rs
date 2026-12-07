// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Error details beyond the status code (ABI-01): a per-thread "last error" text. Every export clears it when it starts
//! and sets it when it fails; `sme_last_error` copies it out. The text is short, UTF-8, and never echoes file content
//! (security.md).

use std::cell::RefCell;

/// Longest text kept, in bytes. Long enough for a reason plus an offset; short enough that no caller needs a large
/// buffer and no file content can leak through a long message.
pub(crate) const MAX_ERROR_TEXT: usize = 512;

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Forgets the last error of this thread.
pub(crate) fn clear() {
    LAST_ERROR.with_borrow_mut(String::clear);
}

/// Sets this thread's last error to `text`, cut at a character boundary to [`MAX_ERROR_TEXT`] bytes.
pub(crate) fn set(text: &str) {
    let mut end = text.len().min(MAX_ERROR_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    LAST_ERROR.with_borrow_mut(|last| {
        last.clear();
        last.push_str(&text[..end]);
    });
}

/// Runs `with` on this thread's last error text.
pub(crate) fn with<R>(with: impl FnOnce(&str) -> R) -> R {
    LAST_ERROR.with_borrow(|last| with(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_long_text_is_cut_at_char_boundary() {
        let text = "é".repeat(MAX_ERROR_TEXT);
        set(&text);
        let kept = with(str::len);
        assert!(kept <= MAX_ERROR_TEXT);
        assert_eq!(kept % 2, 0, "cut inside a two-byte character");
        clear();
        assert_eq!(with(str::len), 0);
    }
}
