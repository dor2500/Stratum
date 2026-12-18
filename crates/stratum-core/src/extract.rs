//! Extraction staging, overwrite handling, mtime restoration, and disk source walking.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Local, NaiveDateTime, TimeZone};

use crate::error::{Error, Result};
use crate::mask;
use crate::model::{OverwriteMode, Progress, ReplaceDecision};
use crate::pathsafe;

static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

/// A temporary hidden directory inside `dest` that cleans itself up on drop.
pub struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    pub fn new(dest: &Path) -> Result<Self> {
        fs::create_dir_all(dest).map_err(|e| Error::File {
            path: dest.to_path_buf(),
            source: e,
        })?;
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = format!(".stratum-tmp-{}-{seq}", std::process::id());
        let path = dest.join(name);
        fs::create_dir_all(&path).map_err(|e| Error::File {
            path: path.clone(),
            source: e,
        })?;
        #[cfg(windows)]
        hide_dir(&path);
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(windows)]
fn hide_dir(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    extern "system" {
        fn SetFileAttributesW(lpFileName: *const u16, dwFileAttributes: u32) -> i32;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN);
    }
}

/// Strips `base_folder` prefix (case-insensitive) when an entry is inside it.
pub fn strip_base(entry_path: &str, base_folder: &str) -> String {
    let norm = pathsafe::normalize_entry_path(entry_path);
    let base = pathsafe::normalize_entry_path(base_folder);
    if base.is_empty() {
        return norm;
    }
    let prefix = format!("{}/", base.to_ascii_lowercase());
    if norm.to_ascii_lowercase().starts_with(&prefix) {
        norm[prefix.len()..].to_string()
    } else {
        norm
    }
}

pub enum CommitOutcome {
    Written,
    Skipped,
}

#[derive(Default)]
pub struct ReplaceState {
    pub yes_to_all: bool,
    pub no_to_all: bool,
}

/// Copies `reader` to `writer` in 64 KiB chunks, polling `progress.cancelled()`.
pub fn copy_with_progress<R: Read + ?Sized, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    progress: &mut dyn Progress,
) -> Result<u64> {
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        total += n as u64;
        progress.advance(n as u64);
    }
    Ok(total)
}

/// Moves a completed staged file into `final_path`, handling conflicts and restoring mtime.
pub fn commit_staged_file(
    staged: &Path,
    final_path: &Path,
    modified: Option<NaiveDateTime>,
    new_size: u64,
    overwrite: OverwriteMode,
    state: &mut ReplaceState,
    progress: &mut dyn Progress,
) -> Result<CommitOutcome> {
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::File {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }

    let mut target = final_path.to_path_buf();
    if target.exists() {
        match overwrite {
            OverwriteMode::Overwrite => {
                let _ = fs::remove_file(&target);
            }
            OverwriteMode::Skip => {
                let _ = fs::remove_file(staged);
                return Ok(CommitOutcome::Skipped);
            }
            OverwriteMode::Rename => {
                target = pathsafe::make_unique(&target);
            }
            OverwriteMode::Ask => {
                if state.yes_to_all {
                    let _ = fs::remove_file(&target);
                } else if state.no_to_all {
                    let _ = fs::remove_file(staged);
                    return Ok(CommitOutcome::Skipped);
                } else {
                    match progress.ask_replace(&target, new_size, modified) {
                        ReplaceDecision::Yes => {
                            let _ = fs::remove_file(&target);
                        }
                        ReplaceDecision::YesToAll => {
                            state.yes_to_all = true;
                            let _ = fs::remove_file(&target);
                        }
                        ReplaceDecision::No => {
                            let _ = fs::remove_file(staged);
                            return Ok(CommitOutcome::Skipped);
                        }
                        ReplaceDecision::NoToAll => {
                            state.no_to_all = true;
                            let _ = fs::remove_file(staged);
                            return Ok(CommitOutcome::Skipped);
                        }
                        ReplaceDecision::Rename => {
                            target = pathsafe::make_unique(&target);
                        }
                        ReplaceDecision::Cancel => {
                            let _ = fs::remove_file(staged);
                            return Err(Error::Cancelled);
                        }
                    }
                }
            }
        }
    }

    fs::rename(staged, &target).map_err(|e| Error::File {
        path: target.clone(),
        source: e,
    })?;

    if let Some(dt) = modified {
        set_file_mtime(&target, dt);
    }

    Ok(CommitOutcome::Written)
}

pub fn set_file_mtime(path: &Path, local_dt: NaiveDateTime) {
    let Some(utc_dt) = Local.from_local_datetime(&local_dt).earliest() else {
        return;
    };
    let secs = utc_dt.timestamp();
    if secs < 0 {
        return;
    }
    let st = UNIX_EPOCH + Duration::from_secs(secs as u64);
    if let Ok(f) = File::options().write(true).open(path) {
        let _ = f.set_modified(st);
    }
}

pub fn system_time_to_local(st: SystemTime) -> Option<NaiveDateTime> {
    let dt: chrono::DateTime<Local> = st.into();
    Some(dt.naive_local())
}

pub fn unix_secs_to_local(secs: i64) -> Option<NaiveDateTime> {
    chrono::DateTime::from_timestamp(secs, 0).map(|dt| dt.with_timezone(&Local).naive_local())
}

/// A collected file or directory from disk ready to be added to an archive.
pub struct DiskItem {
    pub disk_path: PathBuf,
    pub archive_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<NaiveDateTime>,
}

/// Walks `sources` recursively. Each source is stored under its own file_name (plus `base_folder`
/// prefix if non-empty).
pub fn collect_disk_items(
    sources: &[PathBuf],
    base_folder: &str,
    exclude: &[String],
) -> Result<Vec<DiskItem>> {
    let base = pathsafe::normalize_entry_path(base_folder);
    let mut out = Vec::new();
    for src in sources {
        let meta = fs::metadata(src).map_err(|e| Error::File {
            path: src.clone(),
            source: e,
        })?;
        let name = src
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::Other(format!("Invalid source path: {}", src.display())))?;
        if !meta.is_dir() && mask::matches_any(name, exclude) {
            continue;
        }
        let arc_path = if base.is_empty() {
            name.to_string()
        } else {
            format!("{base}/{name}")
        };
        if meta.is_dir() {
            let modified = meta.modified().ok().and_then(system_time_to_local);
            out.push(DiskItem {
                disk_path: src.clone(),
                archive_path: arc_path.clone(),
                is_dir: true,
                size: 0,
                modified,
            });
            walk_dir(src, &arc_path, exclude, &mut out)?;
        } else {
            let modified = meta.modified().ok().and_then(system_time_to_local);
            out.push(DiskItem {
                disk_path: src.clone(),
                archive_path: arc_path,
                is_dir: false,
                size: meta.len(),
                modified,
            });
        }
    }
    Ok(out)
}

fn walk_dir(
    dir: &Path,
    arc_prefix: &str,
    exclude: &[String],
    out: &mut Vec<DiskItem>,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| Error::File {
            path: dir.to_path_buf(),
            source: e,
        })?
        .collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let p = entry.path();
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let meta = fs::metadata(&p).map_err(|e| Error::File {
            path: p.clone(),
            source: e,
        })?;
        if !meta.is_dir() && mask::matches_any(name_str, exclude) {
            continue;
        }
        let arc_path = format!("{arc_prefix}/{name_str}");
        let modified = meta.modified().ok().and_then(system_time_to_local);
        if meta.is_dir() {
            out.push(DiskItem {
                disk_path: p.clone(),
                archive_path: arc_path.clone(),
                is_dir: true,
                size: 0,
                modified,
            });
            walk_dir(&p, &arc_path, exclude, out)?;
        } else {
            out.push(DiskItem {
                disk_path: p,
                archive_path: arc_path,
                is_dir: false,
                size: meta.len(),
                modified,
            });
        }
    }
    Ok(())
}
