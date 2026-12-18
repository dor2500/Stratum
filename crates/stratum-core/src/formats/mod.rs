pub mod rar;
pub mod sevenz;
pub mod single;
pub mod tar;
pub mod zip;

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use crate::error::{Error, Result};
use crate::model::{ArchiveInfo, Entry, Progress};
use crate::split;

/// Helper trait combining `Read + Seek`.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// Opens either a split volume set (`name.001`..) or a regular file as `Box<dyn ReadSeek>`,
/// returning `(reader, physical_size, volume_count)`.
pub fn open_stream(path: &Path) -> Result<(Box<dyn ReadSeek>, u64, usize)> {
    if let Some(parts) = split::volume_parts(path) {
        let count = parts.len();
        let reader = split::SplitReader::open(&parts).map_err(|e| Error::File {
            path: path.to_path_buf(),
            source: e,
        })?;
        let total = reader.total_len();
        return Ok((Box::new(reader), total, count));
    }
    let f = File::open(path).map_err(|e| Error::File {
        path: path.to_path_buf(),
        source: e,
    })?;
    let len = f.metadata()?.len();
    Ok((Box::new(f), len, 1))
}

/// Atomically replaces `dest` with `temp` (on Windows, removes `dest` first if needed or uses rename).
pub fn replace_file(temp: &Path, dest: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        if dest.exists() {
            let backup = dest.with_extension("stratum-bak");
            let _ = std::fs::remove_file(&backup);
            std::fs::rename(dest, &backup).map_err(|e| Error::File {
                path: dest.to_path_buf(),
                source: e,
            })?;
            if let Err(e) = std::fs::rename(temp, dest) {
                let _ = std::fs::rename(&backup, dest);
                return Err(Error::File {
                    path: dest.to_path_buf(),
                    source: e,
                });
            }
            let _ = std::fs::remove_file(&backup);
            return Ok(());
        }
    }
    std::fs::rename(temp, dest).map_err(|e| Error::File {
        path: dest.to_path_buf(),
        source: e,
    })
}

/// Builds a temp path next to `target`.
pub fn temp_path_next_to(target: &Path) -> PathBufWrapper {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("archive");
    let path = parent.join(format!(".{name}.stratum-tmp-{}", std::process::id()));
    PathBufWrapper(path)
}

pub struct PathBufWrapper(pub std::path::PathBuf);

impl Drop for PathBufWrapper {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

pub fn make_info(physical_size: u64, volumes: usize) -> ArchiveInfo {
    ArchiveInfo {
        physical_size,
        volumes,
        solid: false,
        encrypted_headers: false,
        comment: None,
    }
}

#[allow(dead_code)]
fn _assert_progress_used(_p: &mut dyn Progress, _e: &[Entry]) {}
