use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use unrar::error::{Code as RarCode, UnrarError};
use unrar::Archive as RarArchive;

use crate::error::{Error, Result};
use crate::extract::{strip_base, CommitOutcome, ReplaceState, StagingDir};
use crate::model::{
    ArchiveInfo, Entry, ExtractOptions, ExtractReport, Progress, TestReport,
};
use crate::pathsafe;

use super::make_info;

fn map_rar_err(err: UnrarError, had_password: bool) -> Error {
    match err.code {
        RarCode::MissingPassword => Error::PasswordRequired,
        RarCode::BadPassword => Error::WrongPassword,
        RarCode::BadData | RarCode::BadArchive | RarCode::UnknownFormat => {
            if had_password {
                Error::WrongPassword
            } else {
                Error::Corrupt(err.to_string())
            }
        }
        RarCode::EOpen => Error::Other(format!("Cannot open RAR volume: {err}")),
        _ => Error::Other(err.to_string()),
    }
}

fn dos_time_to_naive(dos: u32) -> Option<NaiveDateTime> {
    if dos == 0 {
        return None;
    }
    let time_part = (dos & 0xFFFF) as u16;
    let date_part = ((dos >> 16) & 0xFFFF) as u16;
    let year = ((date_part >> 9) & 0x7F) as i32 + 1980;
    let month = ((date_part >> 5) & 0x0F) as u32;
    let day = (date_part & 0x1F) as u32;
    let hour = ((time_part >> 11) & 0x1F) as u32;
    let min = ((time_part >> 5) & 0x3F) as u32;
    let sec = ((time_part & 0x1F) * 2) as u32;
    let d = NaiveDate::from_ymd_opt(year, month, day)?;
    let t = NaiveTime::from_hms_opt(hour, min, sec)?;
    Some(NaiveDateTime::new(d, t))
}

fn normalize_first_part(path: &Path) -> std::path::PathBuf {
    let arc = RarArchive::new(path);
    arc.first_part()
}

pub fn list(path: &Path, password: Option<&str>) -> Result<(Vec<Entry>, ArchiveInfo)> {
    let first = normalize_first_part(path);
    let physical_size = fs::metadata(&first).map(|m| m.len()).unwrap_or(0);

    let mut open = match password {
        Some(pw) => RarArchive::with_password(&first, &pw).open_for_listing(),
        None => RarArchive::new(&first).open_for_listing(),
    }
    .map_err(|e| map_rar_err(e, password.is_some()))?;

    let mut info = make_info(physical_size, 1);
    info.solid = open.is_solid();
    info.encrypted_headers = open.has_encrypted_headers();

    let mut entries = Vec::new();
    let mut idx = 0usize;
    loop {
        match open.read_header() {
            Ok(Some(cursor)) => {
                let h = cursor.entry();
                let norm = pathsafe::normalize_entry_path(&h.filename.to_string_lossy());
                entries.push(Entry {
                    index: idx,
                    path: norm,
                    is_dir: h.is_directory(),
                    size: if h.is_directory() { 0 } else { h.unpacked_size },
                    packed: 0,
                    modified: dos_time_to_naive(h.file_time),
                    encrypted: h.is_encrypted(),
                    crc: if h.file_crc != 0 { Some(h.file_crc) } else { None },
                    method: Some("RAR".into()),
                });
                idx += 1;
                open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
            }
            Ok(None) => break,
            Err(e) => return Err(map_rar_err(e, password.is_some())),
        }
    }

    Ok((entries, info))
}

pub fn extract(
    path: &Path,
    password: Option<&str>,
    entries: &[Entry],
    indexes: Option<&[usize]>,
    dest: &Path,
    opts: &ExtractOptions,
    progress: &mut dyn Progress,
) -> Result<ExtractReport> {
    let first = normalize_first_part(path);
    let wanted: Option<HashSet<usize>> = indexes.map(|s| s.iter().copied().collect());
    let total: u64 = match indexes {
        Some(idxs) => idxs
            .iter()
            .filter_map(|&i| entries.get(i))
            .filter(|e| !e.is_dir)
            .map(|e| e.size)
            .sum(),
        None => entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum(),
    };
    progress.set_total(total);

    let mut open = match password {
        Some(pw) => RarArchive::with_password(&first, &pw).open_for_processing(),
        None => RarArchive::new(&first).open_for_processing(),
    }
    .map_err(|e| map_rar_err(e, password.is_some()))?;

    let staging = StagingDir::new(dest)?;
    let mut replace_state = ReplaceState::default();
    let mut report = ExtractReport::default();
    let mut idx = 0usize;

    loop {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        match open.read_header() {
            Ok(Some(cursor)) => {
                let cur_idx = idx;
                idx += 1;
                let h = cursor.entry();
                let is_dir = h.is_directory();
                let unpacked_size = h.unpacked_size;
                let file_time = h.file_time;
                let norm = pathsafe::normalize_entry_path(&h.filename.to_string_lossy());
                if let Some(ref set) = wanted {
                    if !set.contains(&cur_idx) {
                        open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                        continue;
                    }
                }
                progress.set_item(&norm);

                let rel = strip_base(&norm, &opts.base_folder);
                if rel.is_empty() {
                    open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                    continue;
                }
                let Some(final_path) = pathsafe::resolve_target(dest, &rel) else {
                    report.errors.push(format!("Skipped unsafe path: {norm}"));
                    open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                    continue;
                };

                if is_dir {
                    fs::create_dir_all(&final_path).map_err(|e| Error::File {
                        path: final_path,
                        source: e,
                    })?;
                    report.folders += 1;
                    open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                    continue;
                }

                let Some(staged_path) = pathsafe::resolve_target(staging.path(), &rel) else {
                    report.errors.push(format!("Skipped unsafe path: {norm}"));
                    open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                    continue;
                };
                if let Some(parent) = staged_path.parent() {
                    fs::create_dir_all(parent)?;
                }

                let modified = dos_time_to_naive(file_time);
                match cursor.read() {
                    Ok((data, next)) => {
                        open = next;
                        let written = data.len() as u64;
                        progress.advance(written);
                        File::create(&staged_path)?.write_all(&data)?;
                        match crate::extract::commit_staged_file(
                            &staged_path,
                            &final_path,
                            modified,
                            unpacked_size,
                            opts.overwrite,
                            &mut replace_state,
                            progress,
                        )? {
                            CommitOutcome::Written => {
                                report.files += 1;
                                report.bytes += written;
                            }
                            CommitOutcome::Skipped => report.skipped += 1,
                        }
                    }
                    Err(e) => {
                        return Err(map_rar_err(e, password.is_some()));
                    }
                }
            }
            Ok(None) => break,
            Err(e) => return Err(map_rar_err(e, password.is_some())),
        }
    }

    Ok(report)
}

pub fn test(
    path: &Path,
    password: Option<&str>,
    entries: &[Entry],
    progress: &mut dyn Progress,
) -> Result<TestReport> {
    let first = normalize_first_part(path);
    let total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    progress.set_total(total);

    let mut open = match password {
        Some(pw) => RarArchive::with_password(&first, &pw).open_for_processing(),
        None => RarArchive::new(&first).open_for_processing(),
    }
    .map_err(|e| map_rar_err(e, password.is_some()))?;

    let mut report = TestReport::default();
    loop {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        match open.read_header() {
            Ok(Some(cursor)) => {
                let h = cursor.entry();
                let is_dir = h.is_directory();
                let unpacked_size = h.unpacked_size;
                let norm = pathsafe::normalize_entry_path(&h.filename.to_string_lossy());
                if is_dir {
                    open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
                    continue;
                }
                progress.set_item(&norm);
                match cursor.test() {
                    Ok(next) => {
                        open = next;
                        report.files += 1;
                        report.bytes += unpacked_size;
                        progress.advance(unpacked_size);
                    }
                    Err(e) => {
                        if matches!(e.code, RarCode::MissingPassword | RarCode::BadPassword) {
                            return Err(map_rar_err(e, password.is_some()));
                        }
                        return Err(map_rar_err(e, password.is_some()));
                    }
                }
            }
            Ok(None) => break,
            Err(e) => return Err(map_rar_err(e, password.is_some())),
        }
    }

    Ok(report)
}

pub fn read_entry(
    path: &Path,
    password: Option<&str>,
    index: usize,
    out: &mut dyn Write,
    progress: &mut dyn Progress,
) -> Result<()> {
    let first = normalize_first_part(path);
    let mut open = match password {
        Some(pw) => RarArchive::with_password(&first, &pw).open_for_processing(),
        None => RarArchive::new(&first).open_for_processing(),
    }
    .map_err(|e| map_rar_err(e, password.is_some()))?;

    let mut idx = 0usize;
    loop {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        match open.read_header() {
            Ok(Some(cursor)) => {
                let cur = idx;
                idx += 1;
                if cur == index {
                    progress.set_total(cursor.entry().unpacked_size);
                    let (data, _) = cursor.read().map_err(|e| map_rar_err(e, password.is_some()))?;
                    out.write_all(&data)?;
                    progress.advance(data.len() as u64);
                    return Ok(());
                }
                open = cursor.skip().map_err(|e| map_rar_err(e, password.is_some()))?;
            }
            Ok(None) => break,
            Err(e) => return Err(map_rar_err(e, password.is_some())),
        }
    }
    Err(Error::Corrupt("Entry not found in RAR".into()))
}


