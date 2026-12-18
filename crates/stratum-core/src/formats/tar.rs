use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

use bzip2::read::BzDecoder;
use bzip2::write::BzEncoder;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use liblzma::read::XzDecoder;
use liblzma::write::XzEncoder;
use tar::{Archive as TarArchive, Builder as TarBuilder, Header};

use crate::error::{Error, Result};
use crate::extract::{
    collect_disk_items, commit_staged_file, copy_with_progress, strip_base, unix_secs_to_local,
    CommitOutcome, ReplaceState, StagingDir,
};
use crate::model::{
    ArchiveInfo, ArchiveKind, CreateOptions, Entry, ExtractOptions, ExtractReport, Level,
    Modification, Progress, TestReport,
};
use crate::pathsafe;

use super::{make_info, open_stream, replace_file, temp_path_next_to};

fn tar_decoder<'a>(kind: ArchiveKind, r: Box<dyn Read + 'a>) -> Result<Box<dyn Read + 'a>> {
    match kind {
        ArchiveKind::Tar => Ok(r),
        ArchiveKind::TarGz => Ok(Box::new(GzDecoder::new(r))),
        ArchiveKind::TarBz2 => Ok(Box::new(BzDecoder::new(r))),
        ArchiveKind::TarXz => Ok(Box::new(XzDecoder::new(r))),
        _ => Err(Error::Unsupported("Not a TAR archive".into())),
    }
}

fn tar_level_num(level: Level) -> u32 {
    match level {
        Level::Store => 0,
        Level::Fastest => 1,
        Level::Fast => 3,
        Level::Normal => 6,
        Level::Good => 8,
        Level::Best => 9,
    }
}

fn tar_encoder<'a, W: Write + 'a>(
    kind: ArchiveKind,
    level: Level,
    w: W,
) -> Result<Box<dyn Write + 'a>> {
    let n = tar_level_num(level);
    match kind {
        ArchiveKind::Tar => Ok(Box::new(w)),
        ArchiveKind::TarGz => Ok(Box::new(GzEncoder::new(w, flate2::Compression::new(n)))),
        ArchiveKind::TarBz2 => Ok(Box::new(BzEncoder::new(w, bzip2::Compression::new(n.max(1))))),
        ArchiveKind::TarXz => Ok(Box::new(XzEncoder::new(w, n))),
        _ => Err(Error::Unsupported("Not a writable TAR format".into())),
    }
}

fn method_str(kind: ArchiveKind) -> String {
    match kind {
        ArchiveKind::Tar => "TAR".into(),
        ArchiveKind::TarGz => "GZip".into(),
        ArchiveKind::TarBz2 => "BZip2".into(),
        ArchiveKind::TarXz => "XZ".into(),
        _ => "TAR".into(),
    }
}

pub fn list(path: &Path, kind: ArchiveKind) -> Result<(Vec<Entry>, ArchiveInfo)> {
    let (stream, physical_size, volumes) = open_stream(path)?;
    let dec = tar_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut arc = TarArchive::new(dec);
    let method = method_str(kind);

    let mut entries = Vec::new();
    let iter = arc
        .entries()
        .map_err(|e| Error::Corrupt(format!("Failed to read TAR: {e}")))?;

    for (idx, item) in iter.enumerate() {
        let entry = item.map_err(|e| Error::Corrupt(format!("Corrupt TAR entry: {e}")))?;
        let header = entry.header();
        let raw_path = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let norm = pathsafe::normalize_entry_path(&raw_path);
        if norm.is_empty() {
            continue;
        }
        let is_dir = header.entry_type().is_dir();
        let size = if is_dir { 0 } else { header.size().unwrap_or(0) };
        let modified = header.mtime().ok().and_then(|s| unix_secs_to_local(s as i64));
        entries.push(Entry {
            index: idx,
            path: norm,
            is_dir,
            size,
            packed: 0,
            modified,
            encrypted: false,
            crc: None,
            method: Some(method.clone()),
        });
    }

    Ok((entries, make_info(physical_size, volumes)))
}

pub fn extract(
    path: &Path,
    kind: ArchiveKind,
    entries: &[Entry],
    indexes: Option<&[usize]>,
    dest: &Path,
    opts: &ExtractOptions,
    progress: &mut dyn Progress,
) -> Result<ExtractReport> {
    let wanted: Option<HashSet<usize>> = indexes.map(|s| s.iter().copied().collect());
    let total: u64 = match indexes {
        Some(idxs) => idxs
            .iter()
            .filter_map(|&i| entries.iter().find(|e| e.index == i))
            .filter(|e| !e.is_dir)
            .map(|e| e.size)
            .sum(),
        None => entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum(),
    };
    progress.set_total(total);

    let (stream, _, _) = open_stream(path)?;
    let dec = tar_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut arc = TarArchive::new(dec);

    let staging = StagingDir::new(dest)?;
    let mut replace_state = ReplaceState::default();
    let mut report = ExtractReport::default();

    let iter = arc
        .entries()
        .map_err(|e| Error::Corrupt(format!("Failed to read TAR: {e}")))?;

    for (idx, item) in iter.enumerate() {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some(ref set) = wanted {
            if !set.contains(&idx) {
                continue;
            }
        }
        let mut entry = item.map_err(|e| Error::Corrupt(format!("Corrupt TAR entry: {e}")))?;
        let raw_path = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let norm = pathsafe::normalize_entry_path(&raw_path);
        if norm.is_empty() {
            continue;
        }
        progress.set_item(&norm);

        let is_dir = entry.header().entry_type().is_dir();
        let size = if is_dir { 0 } else { entry.header().size().unwrap_or(0) };
        let modified = entry
            .header()
            .mtime()
            .ok()
            .and_then(|s| unix_secs_to_local(s as i64));

        let rel = strip_base(&norm, &opts.base_folder);
        if rel.is_empty() {
            continue;
        }
        let Some(final_path) = pathsafe::resolve_target(dest, &rel) else {
            report.errors.push(format!("Skipped unsafe path: {norm}"));
            continue;
        };

        if is_dir {
            fs::create_dir_all(&final_path).map_err(|e| Error::File {
                path: final_path,
                source: e,
            })?;
            report.folders += 1;
            continue;
        }

        let Some(staged_path) = pathsafe::resolve_target(staging.path(), &rel) else {
            report.errors.push(format!("Skipped unsafe path: {norm}"));
            continue;
        };
        if let Some(parent) = staged_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out = File::create(&staged_path)?;
        match copy_with_progress(&mut entry, &mut out, progress) {
            Ok(written) => {
                drop(out);
                match commit_staged_file(
                    &staged_path,
                    &final_path,
                    modified,
                    size,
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
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => {
                report.errors.push(format!("{norm}: {e}"));
                let _ = fs::remove_file(&staged_path);
            }
        }
    }

    Ok(report)
}

pub fn test(
    path: &Path,
    kind: ArchiveKind,
    entries: &[Entry],
    progress: &mut dyn Progress,
) -> Result<TestReport> {
    let total: u64 = entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    progress.set_total(total);

    let (stream, _, _) = open_stream(path)?;
    let dec = tar_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut arc = TarArchive::new(dec);
    let mut report = TestReport::default();
    let mut sink = io::sink();

    let iter = arc
        .entries()
        .map_err(|e| Error::Corrupt(format!("Failed to read TAR: {e}")))?;

    for item in iter {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        let mut entry = item.map_err(|e| Error::Corrupt(format!("Corrupt TAR entry: {e}")))?;
        let raw_path = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let norm = pathsafe::normalize_entry_path(&raw_path);
        if norm.is_empty() || entry.header().entry_type().is_dir() {
            continue;
        }
        progress.set_item(&norm);
        match copy_with_progress(&mut entry, &mut sink, progress) {
            Ok(n) => {
                report.files += 1;
                report.bytes += n;
            }
            Err(Error::Cancelled) => return Err(Error::Cancelled),
            Err(e) => report.errors.push(format!("{norm}: {e}")),
        }
    }
    Ok(report)
}

pub fn read_entry(
    path: &Path,
    kind: ArchiveKind,
    index: usize,
    out: &mut dyn Write,
    progress: &mut dyn Progress,
) -> Result<()> {
    let (stream, _, _) = open_stream(path)?;
    let dec = tar_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut arc = TarArchive::new(dec);
    let iter = arc
        .entries()
        .map_err(|e| Error::Corrupt(format!("Failed to read TAR: {e}")))?;

    for (idx, item) in iter.enumerate() {
        let mut entry = item.map_err(|e| Error::Corrupt(format!("Corrupt TAR entry: {e}")))?;
        if idx == index {
            progress.set_total(entry.header().size().unwrap_or(0));
            copy_with_progress(&mut entry, out, progress)?;
            return Ok(());
        }
    }
    Err(Error::Corrupt("Entry not found in TAR".into()))
}

pub fn create(
    sources: &[std::path::PathBuf],
    dest: &Path,
    kind: ArchiveKind,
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
    let enc = tar_encoder(kind, opts.level, BufWriter::new(file))?;
    let mut builder = TarBuilder::new(enc);

    for item in &items {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&item.archive_path);
        if item.is_dir {
            builder.append_dir(&item.archive_path, &item.disk_path)?;
        } else {
            let mut f = File::open(&item.disk_path).map_err(|e| Error::File {
                path: item.disk_path.clone(),
                source: e,
            })?;
            builder.append_file(&item.archive_path, &mut f)?;
            progress.advance(item.size);
        }
    }

    let enc = builder.into_inner()?;
    drop(enc);
    replace_file(&tmp.0, dest)?;
    Ok(())
}

pub fn modify(
    path: &Path,
    kind: ArchiveKind,
    entries: &[Entry],
    changes: &Modification,
    progress: &mut dyn Progress,
) -> Result<()> {
    let delete_set: HashSet<usize> = changes.delete.iter().copied().collect();
    let new_items = collect_disk_items(&changes.add, &changes.add_to_folder, &[])?;
    let replaced: HashSet<String> = new_items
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
    let dec = tar_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut src_arc = TarArchive::new(dec);

    let tmp = temp_path_next_to(path);
    let out_file = File::create(&tmp.0).map_err(|e| Error::File {
        path: tmp.0.clone(),
        source: e,
    })?;
    let enc = tar_encoder(kind, changes.level, BufWriter::new(out_file))?;
    let mut builder = TarBuilder::new(enc);

    let iter = src_arc
        .entries()
        .map_err(|e| Error::Corrupt(format!("Failed to read TAR: {e}")))?;

    for (idx, item) in iter.enumerate() {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        if delete_set.contains(&idx) {
            continue;
        }
        let mut entry = item.map_err(|e| Error::Corrupt(format!("Corrupt TAR entry: {e}")))?;
        let raw_path = entry
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let norm = pathsafe::normalize_entry_path(&raw_path);
        if norm.is_empty() {
            continue;
        }
        let mut target_name = norm;
        for (old, new) in &rename_pairs {
            let nl = target_name.to_ascii_lowercase();
            let ol = old.to_ascii_lowercase();
            if nl == ol {
                target_name = new.clone();
            } else if nl.starts_with(&format!("{ol}/")) {
                target_name = format!("{new}{}", &target_name[old.len()..]);
            }
        }
        if replaced.contains(&target_name.to_ascii_lowercase()) {
            continue;
        }

        let mut header: Header = entry.header().clone();
        let size = if header.entry_type().is_dir() {
            0
        } else {
            header.size().unwrap_or(0)
        };
        let mut data = Vec::new();
        if size > 0 {
            entry.read_to_end(&mut data)?;
            progress.advance(size);
        }
        header.set_cksum();
        builder.append_data(&mut header, &target_name, data.as_slice())?;
    }

    for item in &new_items {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&item.archive_path);
        if item.is_dir {
            builder.append_dir(&item.archive_path, &item.disk_path)?;
        } else {
            let mut f = File::open(&item.disk_path).map_err(|e| Error::File {
                path: item.disk_path.clone(),
                source: e,
            })?;
            builder.append_file(&item.archive_path, &mut f)?;
            progress.advance(item.size);
        }
    }

    let enc = builder.into_inner()?;
    drop(enc);
    replace_file(&tmp.0, path)?;
    Ok(())
}
