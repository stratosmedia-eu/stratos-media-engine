// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Loads the CLI-01 test vectors from the markdown tables in `tests/vectors/CLI-01-vectors-*.md` (std only).
//! The same tables feed `scripts/cli/vectors.py`; a JSON table can replace this loader later.

use std::fs;
use std::path::{Path, PathBuf};

/// One vector: its id, the command as an argument list (shell quotes removed), the expected route as written.
pub struct Vector {
    pub id: String,
    pub source: String,
    pub argv: Vec<String>,
    pub route: String,
}

fn specs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors")
}

/// Splits a table row on `|` outside backticks.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_code = false;
    for c in line.trim().trim_start_matches('|').trim_end_matches('|').chars() {
        match c {
            '`' => {
                in_code = !in_code;
                current.push(c);
            }
            '|' if !in_code => out.push(std::mem::take(&mut current).trim().to_owned()),
            _ => current.push(c),
        }
    }
    out.push(current.trim().to_owned());
    out
}

/// POSIX-like split: single and double quotes group, backslash is not special (the vectors use none).
pub fn shell_split(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started || !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            (None, c) => current.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    if started || !current.is_empty() {
        out.push(current);
    }
    Some(out)
}

/// All vectors of all files, in file order. Empty when the spec files are not present.
pub fn load_vectors() -> Vec<Vector> {
    let mut files: Vec<_> = fs::read_dir(specs_dir())
        .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("CLI-01-vectors-") && n.ends_with(".md"))
    });
    files.sort();
    let mut vectors = Vec::new();
    for path in files {
        let text = fs::read_to_string(&path).expect("spec file is readable");
        let source = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let mut header: Option<Vec<String>> = None;
        for line in text.lines() {
            if !line.starts_with('|') {
                header = None;
                continue;
            }
            let row = cells(line);
            if row.iter().all(|c| c.chars().all(|ch| ch == '-' || ch == ':')) {
                continue;
            }
            let Some(head) = &header else {
                header = Some(row);
                continue;
            };
            let col = |prefix: &str| head.iter().position(|h| h.to_lowercase().starts_with(prefix));
            let (Some(id), Some(cmd), Some(route)) = (col("#"), col("command").or(col("argument")), col("expected"))
            else {
                continue;
            };
            let command = row[cmd].split('`').nth(1).expect("a backticked command");
            vectors.push(Vector {
                id: row[id].clone(),
                source: source.clone(),
                argv: shell_split(command).expect("balanced quotes in the vector"),
                route: row[route].trim_matches(|c| c == '`' || c == ' ').to_owned(),
            });
        }
    }
    vectors
}
