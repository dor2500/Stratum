use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{AesMode, CompressionMethod, DateTime as ZipDateTime, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
use crate::extract::{
    collect_disk_items, commit_staged_file, copy_with_progress, strip_base, CommitOutcome,
    ReplaceState, StagingDir,
};
use crate::model::{
    ArchiveInfo, CreateOptions, Entry, ExtractOptions, ExtractReport, Level, Modification,
    Progress, TestReport,
};
use crate::pathsafe;

use super::{make_info, open_stream, replace_file, temp_path_next_to};

fn map_zip_err(err: ZipError, had_password: bool) -> Error {
    match err {
        ZipError::InvalidPassword => Error::WrongPassword,
        ZipError::UnsupportedArchive(msg) if msg == ZipError::PASSWORD_REQUIRED => {
            if had_password {
                Error::WrongPassword
            } else {
                Error::PasswordRequired
            }
        }
        ZipError::UnsupportedArchive(msg) => Error::Unsupported(msg.to_string()),
        ZipError::CompressionMethodNotSupported(id) => {
            Error::Unsupported(format!("Unsupported ZIP compression method ({id})"))
        }
        ZipError::InvalidArchive(msg) => Error::Corrupt(msg.to_string()),
        ZipError::Io(e) => Error::Io(e),
        ZipError::FileNotFound => Error::Corrupt("Entry not found in ZIP".into()),
        other => Error::Other(other.to_string()),
    }
}

fn zip_dt_to_naive(dt: Option<ZipDateTime>) -> Option<NaiveDateTime> {
    let dt = dt?;
    let date = NaiveDate::from_ymd_opt(dt.year() as i32, dt.month() as u32, dt.day() as u32)?;
    let time = NaiveTime::from_hms_opt(dt.hour() as u32, dt.minute() as u32, dt.second() as u32)?;
    Some(NaiveDateTime::new(date, time))
}

fn naive_to_zip_dt(dt: NaiveDateTime) -> Option<ZipDateTime> {
    ZipDateTime::from_date_and_time(
        dt.year().clamp(1980, 2107) as u16,
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second() as u8,
    )
    .ok()
}

fn method_name(m: CompressionMethod) -> String {
    match m {
        CompressionMethod::Stored => "Store".into(),
        CompressionMethod::Deflated => "Deflate".into(),
        CompressionMethod::Bzip2 => "BZip2".into(),
        CompressionMethod::Zstd => "Zstd".into(),
        CompressionMethod::Lzma => "LZMA".into(),
        CompressionMethod::Xz => "XZ".into(),
        CompressionMethod::Aes => "AES".into(),
        other => format!("{other:?}"),
    }
}

fn options_for<'a>(
    level: Level,
    password: Option<&'a str>,
    modified: Option<NaiveDateTime>,
    size: u64,
) -> zip::write::FileOptions<'a, 'static, ()> {
    let (method, lvl) = match level {
        Level::Store => (CompressionMethod::Stored, None),
        Level::Fastest => (CompressionMethod::Deflated, Some(1)),
        Level::Fast => (CompressionMethod::Deflated, Some(3)),
        Level::Normal => (CompressionMethod::Deflated, Some(6)),
        Level::Good => (CompressionMethod::Deflated, Some(8)),
        Level::Best => (CompressionMethod::Deflated, Some(9)),
    };
    let mut opts = SimpleFileOptions::default()
        .compression_method(method)
        .compression_level(lvl)
        .large_file(size >= 0xFFFF_FFFF);
    if let Some(dt) = modified.and_then(naive_to_zip_dt) {
        opts = opts.last_modified_time(dt);
    }
    if let Some(pw) = password {
        if !pw.is_empty() {
            return opts.with_aes_encryption(AesMode::Aes256, pw);
        }
    }
    opts
}

pub fn list(path: &Path) -> Result<(Vec<Entry>, ArchiveInfo)> {
    let (stream, physical_size, volumes) = open_stream(path)?;
    let mut arc = ZipArchive::new(stream).map_err(|e| map_zip_err(e, false))?;

    let mut info = make_info(physical_size, volumes);
    let comment_bytes = arc.comment();
    if !comment_bytes.is_empty() {
        info.comment = Some(String::from_utf8_lossy(comment_bytes).into_owned());
    }

    let mut entries = Vec::with_capacity(arc.len());
    for i in 0..arc.len() {
        let f = arc.by_index_raw(i).map_err(|e| map_zip_err(e, false))?;
        let raw_name = f.name().map_err(|e| map_zip_err(e, false))?;
        entries.push(Entry {
            index: i,
            path: pathsafe::normalize_entry_path(&raw_name),
            is_dir: f.is_dir(),
            size: f.size(),
            packed: f.compressed_size(),
            modified: zip_dt_to_naive(f.last_modified()),
            encrypted: f.encrypted(),
            crc: Some(f.crc32()),
            method: Some(method_name(f.compression())),
        });
    }

    Ok((entries, info))
}

fn open_entry<'a, R: Read + io::Seek>(
    arc: &'a mut ZipArchive<R>,
    index: usize,
    password: Option<&str>,
) -> Result<zip::read::ZipFile<'a, R>> {
    match password {
        Some(pw) => arc.by_index_decrypt(index, pw.as_bytes()).map_err(|e| map_zip_err(e, true)),
        None => {
            // Check raw first to see if encrypted so we can return PasswordRequired cleanly.
            let is_enc = arc
                .by_index_raw(index)
                .map(|f| f.encrypted())
                .map_err(|e| map_zip_err(e, false))?;
            if is_enc {
                return Err(Error::PasswordRequired);
            }
            arc.by_index(index).map_err(|e| map_zip_err(e, false))
        }
    }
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
    let (stream, _, _) = open_stream(path)?;
    let mut arc = ZipArchive::new(stream).map_err(|e| map_zip_err(e, password.is_some()))?;

    let selected: Vec<usize> = match indexes {
        Some(idxs) => idxs.to_vec(),
        None => (0..entries.len()).collect(),
    };

    let total: u64 = selected
        .iter()
        .filter_map(|&i| entries.get(i))
        .filter(|e| !e.is_dir)
        .map(|e| e.size)
        .sum();
    progress.set_total(total);

    let staging = StagingDir::new(dest)?;
    let mut replace_state = ReplaceState::default();
    let mut report = ExtractReport::default();

    for &idx in &selected {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        let Some(meta) = entries.get(idx) else {
            continue;
        };
        progress.set_item(&meta.path);

        let rel = strip_base(&meta.path, &opts.base_folder);
        if rel.is_empty() {
            continue;
        }
        let Some(final_path) = pathsafe::resolve_target(dest, &rel) else {
            report.errors.push(format!("Skipped unsafe path: {}", meta.path));
            continue;
        };

        if meta.is_dir {
            fs::create_dir_all(&final_path).map_err(|e| Error::File {
                path: final_path.clone(),
                source: e,
            })?;
            report.folders += 1;
            continue;
        }

        let Some(staged_path) = pathsafe::resolve_target(staging.path(), &rel) else {
            report.errors.push(format!("Skipped unsafe path: {}", meta.path));
            continue;
        };
        if let Some(parent) = staged_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = open_entry(&mut arc, idx, password)?;
        let mut out = File::create(&staged_path)?;
        let copy_res = copy_with_progress(&mut file, &mut out, progress);
        drop(out);

        match copy_res {
            Ok(written) => {
                match commit_staged_file(
                    &staged_path,
                    &final_path,
                    meta.modified,
                    meta.size,
                    opts.overwrite,
                    &mut replace_state,
                    progress,
                )? {
                    CommitOutcome::Written => {
                        report.files += 1;
                        report.bytes += written;
                    }
                    CommitOutcome::Skipped => {
                        report.skipped += 1;
                    }
                }
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                // CRC / auth errors from zip::ZipFile surface on read/EOF.
                let msg = e.to_string();
                if msg.to_ascii_lowercase().contains("password")
                    || msg.to_ascii_lowercase().contains("hmac")
                    || msg.to_ascii_lowercase().contains("authentication")
                {
                    return Err(if password.is_some() {
                        Error::WrongPassword
                    } else {
                        Error::PasswordRequired
                    });
                }
                report.errors.push(format!("{}: {msg}", meta.path));
                if opts.keep_broken {
                    let _ = commit_staged_file(
                        &staged_path,
                        &final_path,
                        meta.modified,
                        meta.size,
                        opts.overwrite,
                        &mut replace_state,
                        progress,
                    );
                } else {
                    let _ = fs::remove_file(&staged_path);
                }
            }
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
    let (stream, _, _) = open_stream(path)?;
    let mut arc = ZipArchive::new(stream).map_err(|e| map_zip_err(e, password.is_some()))?;

    let total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    progress.set_total(total);

    let mut report = TestReport::default();
    let mut sink = io::sink();

    for meta in entries {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        if meta.is_dir {
            continue;
        }
        progress.set_item(&meta.path);
        let mut file = open_entry(&mut arc, meta.index, password)?;
        match copy_with_progress(&mut file, &mut sink, progress) {
            Ok(n) => {
                report.files += 1;
                report.bytes += n;
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                let msg = e.to_string();
                if msg.to_ascii_lowercase().contains("password")
                    || msg.to_ascii_lowercase().contains("hmac")
                    || msg.to_ascii_lowercase().contains("authentication")
                {
                    return Err(if password.is_some() {
                        Error::WrongPassword
                    } else {
                        Error::PasswordRequired
                    });
                }
                report.errors.push(format!("{}: {msg}", meta.path));
            }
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
    let (stream, _, _) = open_stream(path)?;
    let mut arc = ZipArchive::new(stream).map_err(|e| map_zip_err(e, password.is_some()))?;
    let mut file = open_entry(&mut arc, index, password)?;
    progress.set_total(file.size());
    copy_with_progress(&mut file, out, progress)?;
    Ok(())
}

pub fn create(
    sources: &[std::path::PathBuf],
    dest: &Path,
    opts: &CreateOptions,
    progress: &mut dyn Progress,
) -> Result<()> {
    let items = collect_disk_items(sources, "", &opts.exclude)?;
    let total: u64 = items.iter().filter(|i| !i.is_dir).map(|i| i.size).sum();
    progress.set_total(total);

    let tmp = temp_path_next_to(dest);
    let file = File::create(&tmp.0).map_err(|e| Error::File {
        path: tmp.0.clone(),
        source: e,
    })?;
    let mut writer = ZipWriter::new(BufWriter::new(file));

    if let Some(ref comment) = opts.comment {
        writer.set_comment(comment.as_str()).map_err(|e| map_zip_err(e, false))?;
    }

    for item in &items {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&item.archive_path);
        if item.is_dir {
            let dir_opts = SimpleFileOptions::default();
            writer
                .add_directory(&item.archive_path, dir_opts)
                .map_err(|e| map_zip_err(e, false))?;
        } else {
            let file_opts = options_for(
                opts.level,
                opts.password.as_deref(),
                item.modified,
                item.size,
            );
            writer
                .start_file(&item.archive_path, file_opts)
                .map_err(|e| map_zip_err(e, false))?;
            let mut src = File::open(&item.disk_path).map_err(|e| Error::File {
                path: item.disk_path.clone(),
                source: e,
            })?;
            copy_with_progress(&mut src, &mut writer, progress)?;
        }
    }

    let buf_writer = writer.finish().map_err(|e| map_zip_err(e, false))?;
    buf_writer.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    replace_file(&tmp.0, dest)?;
    Ok(())
}

pub fn modify(
    path: &Path,
    entries: &[Entry],
    existing_comment: Option<&str>,
    changes: &Modification,
    progress: &mut dyn Progress,
) -> Result<()> {
    let delete_set: HashSet<usize> = changes.delete.iter().copied().collect();
    let new_items = collect_disk_items(&changes.add, &changes.add_to_folder, &[])?;
    let replaced_paths: HashSet<String> = new_items
        .iter()
        .map(|i| i.archive_path.to_ascii_lowercase())
        .collect();

    let rename_pairs: Vec<(String, String)> = changes
        .rename
        .iter()
        .map(|(o, n)| (pathsafe::normalize_entry_path(o), pathsafe::normalize_entry_path(n)))
        .collect();

    let total: u64 = new_items.iter().filter(|i| !i.is_dir).map(|i| i.size).sum();
    progress.set_total(total);

    let (stream, _, _) = open_stream(path)?;
    let mut src_arc = ZipArchive::new(stream).map_err(|e| map_zip_err(e, false))?;

    let tmp = temp_path_next_to(path);
    let out_file = File::create(&tmp.0).map_err(|e| Error::File {
        path: tmp.0.clone(),
        source: e,
    })?;
    let mut writer = ZipWriter::new(BufWriter::new(out_file));

    match &changes.comment {
        Some(Some(c)) => writer.set_comment(c.as_str()).map_err(|e| map_zip_err(e, false))?,
        Some(None) => {}
        None => {
            if let Some(c) = existing_comment {
                writer.set_comment(c).map_err(|e| map_zip_err(e, false))?;
            }
        }
    }

    // Track renamed paths so we don't duplicate if multiple renames target the same thing.
    let mut seen_out: HashMap<String, ()> = HashMap::new();

    for entry in entries {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        if delete_set.contains(&entry.index) {
            continue;
        }
        let mut target_name = entry.path.clone();
        for (old, new) in &rename_pairs {
            let norm_lower = target_name.to_ascii_lowercase();
            let old_lower = old.to_ascii_lowercase();
            if norm_lower == old_lower {
                target_name = new.clone();
            } else if norm_lower.starts_with(&format!("{old_lower}/")) {
                target_name = format!("{new}{}", &target_name[old.len()..]);
            }
        }

        let lower = target_name.to_ascii_lowercase();
        if replaced_paths.contains(&lower) || seen_out.contains_key(&lower) {
            continue;
        }
        seen_out.insert(lower, ());

        let raw = src_arc
            .by_index_raw(entry.index)
            .map_err(|e| map_zip_err(e, false))?;
        if target_name == entry.path {
            writer.raw_copy_file(raw).map_err(|e| map_zip_err(e, false))?;
        } else {
            let name_with_slash = if entry.is_dir && !target_name.ends_with('/') {
                format!("{target_name}/")
            } else {
                target_name
            };
            writer
                .raw_copy_file_rename(raw, name_with_slash)
                .map_err(|e| map_zip_err(e, false))?;
        }
    }

    for item in &new_items {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&item.archive_path);
        if item.is_dir {
            writer
                .add_directory(&item.archive_path, SimpleFileOptions::default())
                .map_err(|e| map_zip_err(e, false))?;
        } else {
            let opts = options_for(
                changes.level,
                changes.password.as_deref(),
                item.modified,
                item.size,
            );
            writer
                .start_file(&item.archive_path, opts)
                .map_err(|e| map_zip_err(e, false))?;
            let mut src = File::open(&item.disk_path).map_err(|e| Error::File {
                path: item.disk_path.clone(),
                source: e,
            })?;
            copy_with_progress(&mut src, &mut writer, progress)?;
        }
    }

    let buf_writer = writer.finish().map_err(|e| map_zip_err(e, false))?;
    buf_writer.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    replace_file(&tmp.0, path)?;
    Ok(())
}
