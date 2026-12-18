//! Archive format detection by magic bytes and extension.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::model::ArchiveKind;
use crate::split;

/// Lower-case extensions (with dot) that Stratum opens as archives. Used for the
/// Explorer menu, file associations and deciding whether double-click opens a file inside
/// Stratum.
pub const ARCHIVE_EXTENSIONS: &[&str] = &[
    ".zip", ".7z", ".rar", ".tar", ".gz", ".tgz", ".bz2", ".tbz", ".tbz2", ".xz", ".txz", ".001",
    ".jar", ".cbz", ".cbr",
];

/// True when the file name has one of [`ARCHIVE_EXTENSIONS`] (case-insensitive).
pub fn is_archive_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    ARCHIVE_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
}

/// Determines the format from the file's magic bytes, falling back to the extension
/// (`.tar.gz`, `.tgz` -> TarGz etc.). For split `x.zip.001` it looks inside the joined data.
/// Returns `None` when the file is not a supported archive.
pub fn detect_kind(path: &Path) -> Option<ArchiveKind> {
    let mut head = [0u8; 512];
    let n = if let Some(parts) = split::volume_parts(path) {
        let mut r = split::SplitReader::open(&parts).ok()?;
        r.read(&mut head).ok()?
    } else {
        let mut f = File::open(path).ok()?;
        f.read(&mut head).ok()?
    };
    let buf = &head[..n];
    let lower = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let base_lower = if let Some(pos) = lower.rfind('.') {
        let tail = &lower[pos + 1..];
        if tail.len() == 3 && tail.bytes().all(|b| b.is_ascii_digit()) {
            &lower[..pos]
        } else {
            lower.as_str()
        }
    } else {
        lower.as_str()
    };

    if buf.starts_with(b"PK\x03\x04") || buf.starts_with(b"PK\x05\x06") || buf.starts_with(b"PK\x01\x02") {
        return Some(ArchiveKind::Zip);
    }
    if buf.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        return Some(ArchiveKind::SevenZip);
    }
    if buf.starts_with(b"Rar!\x1A\x07\x00") || buf.starts_with(b"Rar!\x1A\x07\x01\x00") {
        return Some(ArchiveKind::Rar);
    }
    if buf.len() >= 263 && &buf[257..262] == b"ustar" {
        return Some(ArchiveKind::Tar);
    }
    if buf.starts_with(&[0x1F, 0x8B]) {
        if base_lower.ends_with(".tar.gz") || base_lower.ends_with(".tgz") {
            return Some(ArchiveKind::TarGz);
        }
        return Some(ArchiveKind::Gzip);
    }
    if buf.starts_with(b"BZh") {
        if base_lower.ends_with(".tar.bz2")
            || base_lower.ends_with(".tbz2")
            || base_lower.ends_with(".tbz")
        {
            return Some(ArchiveKind::TarBz2);
        }
        return Some(ArchiveKind::Bzip2);
    }
    if buf.starts_with(&[0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00]) {
        if base_lower.ends_with(".tar.xz") || base_lower.ends_with(".txz") {
            return Some(ArchiveKind::TarXz);
        }
        return Some(ArchiveKind::Xz);
    }

    if base_lower.ends_with(".tar.gz") || base_lower.ends_with(".tgz") {
        Some(ArchiveKind::TarGz)
    } else if base_lower.ends_with(".tar.bz2") || base_lower.ends_with(".tbz2") || base_lower.ends_with(".tbz") {
        Some(ArchiveKind::TarBz2)
    } else if base_lower.ends_with(".tar.xz") || base_lower.ends_with(".txz") {
        Some(ArchiveKind::TarXz)
    } else if base_lower.ends_with(".tar") {
        Some(ArchiveKind::Tar)
    } else if base_lower.ends_with(".zip") || base_lower.ends_with(".jar") || base_lower.ends_with(".cbz") {
        Some(ArchiveKind::Zip)
    } else if base_lower.ends_with(".7z") {
        Some(ArchiveKind::SevenZip)
    } else if base_lower.ends_with(".rar") || base_lower.ends_with(".cbr") {
        Some(ArchiveKind::Rar)
    } else if base_lower.ends_with(".gz") {
        Some(ArchiveKind::Gzip)
    } else if base_lower.ends_with(".bz2") {
        Some(ArchiveKind::Bzip2)
    } else if base_lower.ends_with(".xz") {
        Some(ArchiveKind::Xz)
    } else {
        None
    }
}
