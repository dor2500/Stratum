//! Keeps extracted files inside the destination folder ("zip slip" protection).

use std::path::{Path, PathBuf};

/// Path with forward slashes and no empty, leading or trailing segments ("a\\b//c/" -> "a/b/c").
pub fn normalize_entry_path(path: &str) -> String {
    path.split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

fn is_reserved_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name);
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn sanitize_segment(raw: &str) -> Option<String> {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    while s.ends_with([' ', '.']) {
        s.pop();
    }
    if s.is_empty() {
        return None;
    }
    if is_reserved_device_name(&s) {
        s.insert(0, '_');
    }
    Some(s)
}

/// Maps an archive entry path to a path under `root`. Returns None when the entry would land
/// outside `root` (a ".." segment, absolute path, drive letter) or has no usable name.
/// Characters invalid in Windows file names (`<>:"|?*` and control chars) become '_';
/// trailing spaces / dots are trimmed; reserved device names (CON, NUL, COM1, ...) get a '_' prefix.
pub fn resolve_target(root: &Path, entry_path: &str) -> Option<PathBuf> {
    if entry_path.starts_with('/') || entry_path.starts_with('\\') {
        return None;
    }
    let mut parts = entry_path.split(['/', '\\']).filter(|s| !s.is_empty());
    let first = parts.next()?;
    let bytes = first.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }

    let mut out = root.to_path_buf();
    let mut count = 0usize;
    for raw in std::iter::once(first).chain(parts) {
        if raw == "." {
            continue;
        }
        if raw == ".." {
            return None;
        }
        let clean = sanitize_segment(raw)?;
        out.push(clean);
        count += 1;
    }
    if count == 0 {
        None
    } else {
        Some(out)
    }
}

/// Returns `path` if free, otherwise "name (2).ext", "name (3).ext", ... (first free one).
pub fn make_unique(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    for i in 2u32.. {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}
