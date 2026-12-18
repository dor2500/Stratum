use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Local, NaiveDateTime, TimeZone};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{
    Archive as SzArchive, ArchiveEntry as SzEntry, ArchiveReader as SzReader,
    ArchiveWriter as SzWriter, EncoderConfiguration, EncoderMethod, Error as SzError, NtTime,
    Password, SourceReader,
};

use crate::error::{Error, Result};
use crate::extract::{
    collect_disk_items, commit_staged_file, copy_with_progress, strip_base, system_time_to_local,
    CommitOutcome, ReplaceState, StagingDir,
};
use crate::model::{
    ArchiveInfo, CreateOptions, Entry, ExtractOptions, ExtractReport, Level, Modification,
    Progress, TestReport,
};
use crate::pathsafe;

use super::{make_info, open_stream, replace_file, temp_path_next_to};

fn map_sz_err(err: SzError, had_password: bool) -> Error {
    match err {
        SzError::PasswordRequired => {
            if had_password {
                Error::WrongPassword
            } else {
                Error::PasswordRequired
            }
        }
        SzError::MaybeBadPassword(_) => {
            if had_password {
                Error::WrongPassword
            } else {
                Error::PasswordRequired
            }
        }
        SzError::ChecksumVerificationFailed => {
            if had_password {
                Error::WrongPassword
            } else {
                Error::Corrupt("7z checksum verification failed".into())
            }
        }
        SzError::BadSignature(_) => Error::Corrupt("Invalid 7z signature".into()),
        SzError::UnsupportedVersion { major, minor } => {
            Error::Unsupported(format!("Unsupported 7z version {major}.{minor}"))
        }
        SzError::UnsupportedCompressionMethod(m) => {
            Error::Unsupported(format!("Unsupported 7z compression method: {m}"))
        }
        SzError::Unsupported(m) => Error::Unsupported(m.to_string()),
        SzError::Io(e, ctx) => {
            if e.kind() == io::ErrorKind::InvalidData && had_password {
                Error::WrongPassword
            } else if ctx.is_empty() {
                Error::Io(e)
            } else {
                Error::Other(format!("{ctx}: {e}"))
            }
        }
        other => {
            let msg = other.to_string();
            if msg.to_ascii_lowercase().contains("password") {
                if had_password {
                    Error::WrongPassword
                } else {
                    Error::PasswordRequired
                }
            } else {
                Error::Corrupt(msg)
            }
        }
    }
}

fn nt_to_local(nt: NtTime) -> Option<NaiveDateTime> {
    let st: SystemTime = nt.into();
    system_time_to_local(st)
}

fn local_to_nt(dt: NaiveDateTime) -> NtTime {
    let Some(utc) = Local.from_local_datetime(&dt).earliest() else {
        return NtTime::now();
    };
    let secs = utc.timestamp();
    if secs < 0 {
        return NtTime::now();
    }
    let st = UNIX_EPOCH + Duration::from_secs(secs as u64);
    // Windows FILETIME: 100-ns intervals since 1601-01-01; diff from 1970-01-01 is 11644473600s
    let ft = (st
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 11_644_473_600)
        * 10_000_000;
    NtTime::from(ft)
}

fn encoder_methods(level: Level, password: Option<&str>) -> Vec<EncoderConfiguration> {
    let mut methods = Vec::new();
    if let Some(pw) = password {
        if !pw.is_empty() {
            methods.push(EncoderConfiguration::new(EncoderMethod::AES256_SHA256).with_options(
                sevenz_rust2::encoder_options::EncoderOptions::Aes(AesEncoderOptions::new(
                    Password::from(pw),
                )),
            ));
        }
    }
    let comp = match level {
        Level::Store => EncoderConfiguration::new(EncoderMethod::COPY),
        Level::Fastest => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(
                Lzma2Options::from_level(1),
            )),
        Level::Fast => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(
                Lzma2Options::from_level(3),
            )),
        Level::Normal => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(
                Lzma2Options::from_level(5),
            )),
        Level::Good => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(
                Lzma2Options::from_level(7),
            )),
        Level::Best => EncoderConfiguration::new(EncoderMethod::LZMA2)
            .with_options(sevenz_rust2::encoder_options::EncoderOptions::Lzma2(
                Lzma2Options::from_level(9),
            )),
    };
    methods.push(comp);
    methods
}

fn sz_entry_encrypted(archive: &SzArchive, entry: &SzEntry) -> bool {
    let _ = entry;
    archive.blocks.iter().any(|b| {
        b.coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
    })
}

pub fn list(path: &Path, password: Option<&str>) -> Result<(Vec<Entry>, ArchiveInfo)> {
    let (mut stream, physical_size, volumes) = open_stream(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let arc = SzArchive::read(&mut stream, &pw).map_err(|e| map_sz_err(e, password.is_some()))?;

    let mut info = make_info(physical_size, volumes);
    info.solid = arc.is_solid;
    info.encrypted_headers = password.is_some()
        && SzArchive::read(&mut {
            let (s, _, _) = open_stream(path)?;
            s
        }, &Password::empty())
        .is_err();

    let archive_has_aes = arc.blocks.iter().any(|b| {
        b.coders
            .iter()
            .any(|c| c.encoder_method_id() == EncoderMethod::ID_AES256_SHA256)
    });

    let entries = arc
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let modified = if f.has_last_modified_date {
                nt_to_local(f.last_modified_date)
            } else {
                None
            };
            let method = arc
                .blocks
                .get(i)
                .and_then(|b| b.coders.last())
                .map(|c| c.encoder_method_id())
                .map(|id| {
                    if id == EncoderMethod::ID_LZMA2 {
                        "LZMA2".to_string()
                    } else if id == EncoderMethod::ID_LZMA {
                        "LZMA".to_string()
                    } else if id == EncoderMethod::ID_COPY {
                        "Store".to_string()
                    } else {
                        "7z".to_string()
                    }
                });
            let _ = sz_entry_encrypted(&arc, f);
            Entry {
                index: i,
                path: pathsafe::normalize_entry_path(&f.name),
                is_dir: f.is_directory,
                size: f.size,
                packed: f.compressed_size,
                modified,
                encrypted: archive_has_aes && !f.is_directory,
                crc: if f.has_crc { Some(f.crc as u32) } else { None },
                method,
            }
        })
        .collect();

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
    let (stream, _, _) = open_stream(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SzReader::new(stream, pw).map_err(|e| map_sz_err(e, password.is_some()))?;

    let wanted_names: Option<HashSet<String>> = indexes.map(|idxs| {
        idxs.iter()
            .filter_map(|&i| entries.get(i))
            .map(|e| e.path.to_ascii_lowercase())
            .collect()
    });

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

    let staging = StagingDir::new(dest)?;
    let mut replace_state = ReplaceState::default();
    let mut report = ExtractReport::default();
    let mut inner_err: Option<Error> = None;

    let res = reader.for_each_entries(|sz_entry, r| {
        if progress.cancelled() {
            inner_err = Some(Error::Cancelled);
            return Ok(false);
        }
        let norm = pathsafe::normalize_entry_path(&sz_entry.name);
        if let Some(ref set) = wanted_names {
            if !set.contains(&norm.to_ascii_lowercase()) {
                return Ok(true);
            }
        }
        progress.set_item(&norm);

        let rel = strip_base(&norm, &opts.base_folder);
        if rel.is_empty() {
            return Ok(true);
        }
        let Some(final_path) = pathsafe::resolve_target(dest, &rel) else {
            report.errors.push(format!("Skipped unsafe path: {norm}"));
            return Ok(true);
        };

        if sz_entry.is_directory {
            if let Err(e) = fs::create_dir_all(&final_path) {
                inner_err = Some(Error::File {
                    path: final_path,
                    source: e,
                });
                return Ok(false);
            }
            report.folders += 1;
            return Ok(true);
        }

        let Some(staged_path) = pathsafe::resolve_target(staging.path(), &rel) else {
            report.errors.push(format!("Skipped unsafe path: {norm}"));
            return Ok(true);
        };
        if let Some(parent) = staged_path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                inner_err = Some(Error::File {
                    path: parent.to_path_buf(),
                    source: e,
                });
                return Ok(false);
            }
        }

        let mut out = match File::create(&staged_path) {
            Ok(f) => f,
            Err(e) => {
                inner_err = Some(Error::File {
                    path: staged_path,
                    source: e,
                });
                return Ok(false);
            }
        };

        let modified = if sz_entry.has_last_modified_date {
            nt_to_local(sz_entry.last_modified_date)
        } else {
            None
        };

        match copy_with_progress(r, &mut out, progress) {
            Ok(written) => {
                drop(out);
                match commit_staged_file(
                    &staged_path,
                    &final_path,
                    modified,
                    sz_entry.size,
                    opts.overwrite,
                    &mut replace_state,
                    progress,
                ) {
                    Ok(CommitOutcome::Written) => {
                        report.files += 1;
                        report.bytes += written;
                    }
                    Ok(CommitOutcome::Skipped) => {
                        report.skipped += 1;
                    }
                    Err(e) => {
                        inner_err = Some(e);
                        return Ok(false);
                    }
                }
            }
            Err(Error::Cancelled) => {
                inner_err = Some(Error::Cancelled);
                return Ok(false);
            }
            Err(e) => {
                drop(out);
                let msg = e.to_string();
                if msg.to_ascii_lowercase().contains("password") {
                    inner_err = Some(if password.is_some() {
                        Error::WrongPassword
                    } else {
                        Error::PasswordRequired
                    });
                    return Ok(false);
                }
                report.errors.push(format!("{norm}: {msg}"));
                if opts.keep_broken {
                    let _ = commit_staged_file(
                        &staged_path,
                        &final_path,
                        modified,
                        sz_entry.size,
                        opts.overwrite,
                        &mut replace_state,
                        progress,
                    );
                } else {
                    let _ = fs::remove_file(&staged_path);
                }
            }
        }
        Ok(true)
    });

    if let Some(e) = inner_err {
        return Err(e);
    }
    res.map_err(|e| map_sz_err(e, password.is_some()))?;
    Ok(report)
}

pub fn test(
    path: &Path,
    password: Option<&str>,
    entries: &[Entry],
    progress: &mut dyn Progress,
) -> Result<TestReport> {
    let (stream, _, _) = open_stream(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SzReader::new(stream, pw).map_err(|e| map_sz_err(e, password.is_some()))?;

    let total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    progress.set_total(total);

    let mut report = TestReport::default();
    let mut inner_err: Option<Error> = None;
    let mut sink = io::sink();

    let res = reader.for_each_entries(|sz_entry, r| {
        if progress.cancelled() {
            inner_err = Some(Error::Cancelled);
            return Ok(false);
        }
        if sz_entry.is_directory {
            return Ok(true);
        }
        let norm = pathsafe::normalize_entry_path(&sz_entry.name);
        progress.set_item(&norm);
        match copy_with_progress(r, &mut sink, progress) {
            Ok(n) => {
                report.files += 1;
                report.bytes += n;
            }
            Err(Error::Cancelled) => {
                inner_err = Some(Error::Cancelled);
                return Ok(false);
            }
            Err(e) => {
                report.errors.push(format!("{norm}: {e}"));
            }
        }
        Ok(true)
    });

    if let Some(e) = inner_err {
        return Err(e);
    }
    res.map_err(|e| map_sz_err(e, password.is_some()))?;
    Ok(report)
}

pub fn read_entry(
    path: &Path,
    password: Option<&str>,
    entries: &[Entry],
    index: usize,
    out: &mut dyn Write,
    progress: &mut dyn Progress,
) -> Result<()> {
    let target = entries
        .get(index)
        .ok_or_else(|| Error::Corrupt("Entry index out of range".into()))?;
    let target_lower = target.path.to_ascii_lowercase();
    progress.set_total(target.size);

    let (stream, _, _) = open_stream(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SzReader::new(stream, pw).map_err(|e| map_sz_err(e, password.is_some()))?;

    let mut inner_err: Option<Error> = None;
    let mut found = false;

    let res = reader.for_each_entries(|sz_entry, r| {
        if progress.cancelled() {
            inner_err = Some(Error::Cancelled);
            return Ok(false);
        }
        let norm = pathsafe::normalize_entry_path(&sz_entry.name);
        if norm.to_ascii_lowercase() == target_lower {
            found = true;
            if let Err(e) = copy_with_progress(r, out, progress) {
                inner_err = Some(e);
            }
            return Ok(false);
        }
        Ok(true)
    });

    if let Some(e) = inner_err {
        return Err(e);
    }
    res.map_err(|e| map_sz_err(e, password.is_some()))?;
    if !found {
        return Err(Error::Corrupt("Entry not found in 7z archive".into()));
    }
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
    let mut writer = SzWriter::new(BufWriter::new(file)).map_err(|e| map_sz_err(e, false))?;
    writer.set_content_methods(encoder_methods(opts.level, opts.password.as_deref()));
    if opts.encrypt_names && opts.password.as_deref().is_some_and(|p| !p.is_empty()) {
        writer.set_encrypt_header(true);
    }

    if opts.solid {
        let mut sz_entries = Vec::new();
        let mut readers: Vec<SourceReader<Box<dyn Read>>> = Vec::new();
        for item in &items {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            progress.set_item(&item.archive_path);
            if item.is_dir {
                let mut e = SzEntry::new_directory(&item.archive_path);
                if let Some(dt) = item.modified {
                    e.has_last_modified_date = true;
                    e.last_modified_date = local_to_nt(dt);
                }
                writer
                    .push_archive_entry::<File>(e, None)
                    .map_err(|e| map_sz_err(e, false))?;
            } else {
                let mut e = SzEntry::new_file(&item.archive_path);
                e.size = item.size;
                if let Some(dt) = item.modified {
                    e.has_last_modified_date = true;
                    e.last_modified_date = local_to_nt(dt);
                }
                let f = File::open(&item.disk_path).map_err(|e| Error::File {
                    path: item.disk_path.clone(),
                    source: e,
                })?;
                sz_entries.push(e);
                readers.push(SourceReader::new(Box::new(f) as Box<dyn Read>));
                progress.advance(item.size);
            }
        }
        if !sz_entries.is_empty() {
            writer
                .push_archive_entries(sz_entries, readers)
                .map_err(|e| map_sz_err(e, false))?;
        }
    } else {
        for item in &items {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            progress.set_item(&item.archive_path);
            if item.is_dir {
                let mut e = SzEntry::new_directory(&item.archive_path);
                if let Some(dt) = item.modified {
                    e.has_last_modified_date = true;
                    e.last_modified_date = local_to_nt(dt);
                }
                writer
                    .push_archive_entry::<File>(e, None)
                    .map_err(|e| map_sz_err(e, false))?;
            } else {
                let mut e = SzEntry::new_file(&item.archive_path);
                e.size = item.size;
                if let Some(dt) = item.modified {
                    e.has_last_modified_date = true;
                    e.last_modified_date = local_to_nt(dt);
                }
                let f = File::open(&item.disk_path).map_err(|e| Error::File {
                    path: item.disk_path.clone(),
                    source: e,
                })?;
                writer
                    .push_archive_entry(e, Some(f))
                    .map_err(|e| map_sz_err(e, false))?;
                progress.advance(item.size);
            }
        }
    }

    let buf_writer = writer.finish()?;
    buf_writer.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    replace_file(&tmp.0, dest)?;
    Ok(())
}

pub fn modify(
    path: &Path,
    password: Option<&str>,
    entries: &[Entry],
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

    let total: u64 = entries
        .iter()
        .filter(|e| !e.is_dir && !delete_set.contains(&e.index))
        .map(|e| e.size)
        .sum::<u64>()
        + new_items.iter().filter(|i| !i.is_dir).map(|i| i.size).sum::<u64>();
    progress.set_total(total);

    let (stream, _, _) = open_stream(path)?;
    let pw = password.map(Password::from).unwrap_or_else(Password::empty);
    let mut reader =
        SzReader::new(stream, pw).map_err(|e| map_sz_err(e, password.is_some()))?;

    let tmp = temp_path_next_to(path);
    let out_file = File::create(&tmp.0).map_err(|e| Error::File {
        path: tmp.0.clone(),
        source: e,
    })?;
    let mut writer = SzWriter::new(BufWriter::new(out_file)).map_err(|e| map_sz_err(e, false))?;
    let eff_pw = changes.password.as_deref().or(password);
    writer.set_content_methods(encoder_methods(changes.level, eff_pw));

    let mut index_by_path: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for e in entries {
        index_by_path.insert(e.path.to_ascii_lowercase(), e.index);
    }

    let mut inner_err: Option<Error> = None;
    let res = reader.for_each_entries(|sz_entry, r| {
        if progress.cancelled() {
            inner_err = Some(Error::Cancelled);
            return Ok(false);
        }
        let norm = pathsafe::normalize_entry_path(&sz_entry.name);
        if let Some(&idx) = index_by_path.get(&norm.to_ascii_lowercase()) {
            if delete_set.contains(&idx) {
                return Ok(true);
            }
        }
        let mut target_name = norm.clone();
        for (old, new) in &rename_pairs {
            let nl = target_name.to_ascii_lowercase();
            let ol = old.to_ascii_lowercase();
            if nl == ol {
                target_name = new.clone();
            } else if nl.starts_with(&format!("{ol}/")) {
                target_name = format!("{new}{}", &target_name[old.len()..]);
            }
        }
        if replaced_paths.contains(&target_name.to_ascii_lowercase()) {
            return Ok(true);
        }
        progress.set_item(&target_name);
        if sz_entry.is_directory {
            let mut e = SzEntry::new_directory(&target_name);
            e.has_last_modified_date = sz_entry.has_last_modified_date;
            e.last_modified_date = sz_entry.last_modified_date;
            if let Err(err) = writer.push_archive_entry::<File>(e, None) {
                inner_err = Some(map_sz_err(err, false));
                return Ok(false);
            }
        } else {
            let mut e = SzEntry::new_file(&target_name);
            e.size = sz_entry.size;
            e.has_last_modified_date = sz_entry.has_last_modified_date;
            e.last_modified_date = sz_entry.last_modified_date;
            if let Err(err) = writer.push_archive_entry(e, Some(r)) {
                inner_err = Some(map_sz_err(err, false));
                return Ok(false);
            }
            progress.advance(sz_entry.size);
        }
        Ok(true)
    });

    if let Some(e) = inner_err {
        return Err(e);
    }
    res.map_err(|e| map_sz_err(e, password.is_some()))?;

    for item in &new_items {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&item.archive_path);
        if item.is_dir {
            let mut e = SzEntry::new_directory(&item.archive_path);
            if let Some(dt) = item.modified {
                e.has_last_modified_date = true;
                e.last_modified_date = local_to_nt(dt);
            }
            writer
                .push_archive_entry::<File>(e, None)
                .map_err(|e| map_sz_err(e, false))?;
        } else {
            let mut e = SzEntry::new_file(&item.archive_path);
            e.size = item.size;
            if let Some(dt) = item.modified {
                e.has_last_modified_date = true;
                e.last_modified_date = local_to_nt(dt);
            }
            let f = File::open(&item.disk_path).map_err(|e| Error::File {
                path: item.disk_path.clone(),
                source: e,
            })?;
            writer
                .push_archive_entry(e, Some(f))
                .map_err(|e| map_sz_err(e, false))?;
            progress.advance(item.size);
        }
    }

    let buf_writer = writer.finish()?;
    buf_writer.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    replace_file(&tmp.0, path)?;
    Ok(())
}
