use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;

use bzip2::read::BzDecoder;
use flate2::read::GzDecoder;
use liblzma::read::XzDecoder;

use crate::error::{Error, Result};
use crate::extract::{
    copy_with_progress, system_time_to_local, CommitOutcome, ReplaceState, StagingDir,
};
use crate::model::{
    ArchiveInfo, ArchiveKind, Entry, ExtractOptions, ExtractReport, Progress, TestReport,
};
use crate::pathsafe;

use super::{make_info, open_stream};

fn single_decoder<'a>(kind: ArchiveKind, r: Box<dyn Read + 'a>) -> Result<Box<dyn Read + 'a>> {
    match kind {
        ArchiveKind::Gzip => Ok(Box::new(GzDecoder::new(r))),
        ArchiveKind::Bzip2 => Ok(Box::new(BzDecoder::new(r))),
        ArchiveKind::Xz => Ok(Box::new(XzDecoder::new(r))),
        _ => Err(Error::Unsupported("Not a single-file compressed stream".into())),
    }
}

fn inner_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("data");
    stem.to_string()
}

pub fn list(path: &Path, kind: ArchiveKind) -> Result<(Vec<Entry>, ArchiveInfo)> {
    let (stream, physical_size, volumes) = open_stream(path)?;
    drop(stream);
    let modified = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(system_time_to_local);
    let entry = Entry {
        index: 0,
        path: inner_name(path),
        is_dir: false,
        size: 0,
        packed: physical_size,
        modified,
        encrypted: false,
        crc: None,
        method: Some(kind.display_name().to_string()),
    };
    Ok((vec![entry], make_info(physical_size, volumes)))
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
    if let Some(idxs) = indexes {
        if !idxs.contains(&0) {
            return Ok(ExtractReport::default());
        }
    }
    let Some(meta) = entries.first() else {
        return Ok(ExtractReport::default());
    };
    progress.set_total(meta.packed);
    progress.set_item(&meta.path);

    let Some(final_path) = pathsafe::resolve_target(dest, &meta.path) else {
        return Ok(ExtractReport::default());
    };
    let staging = StagingDir::new(dest)?;
    let Some(staged_path) = pathsafe::resolve_target(staging.path(), &meta.path) else {
        return Ok(ExtractReport::default());
    };

    let (stream, _, _) = open_stream(path)?;
    let mut dec = single_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut out = File::create(&staged_path)?;
    let written = copy_with_progress(&mut dec, &mut out, progress)?;
    drop(out);

    let mut report = ExtractReport::default();
    let mut state = ReplaceState::default();
    match crate::extract::commit_staged_file(
        &staged_path,
        &final_path,
        meta.modified,
        written,
        opts.overwrite,
        &mut state,
        progress,
    )? {
        CommitOutcome::Written => {
            report.files = 1;
            report.bytes = written;
        }
        CommitOutcome::Skipped => report.skipped = 1,
    }
    Ok(report)
}

pub fn test(
    path: &Path,
    kind: ArchiveKind,
    entries: &[Entry],
    progress: &mut dyn Progress,
) -> Result<TestReport> {
    let Some(meta) = entries.first() else {
        return Ok(TestReport::default());
    };
    progress.set_item(&meta.path);
    let (stream, _, _) = open_stream(path)?;
    let mut dec = single_decoder(kind, Box::new(BufReader::new(stream)))?;
    let mut sink = io::sink();
    let mut report = TestReport::default();
    match copy_with_progress(&mut dec, &mut sink, progress) {
        Ok(n) => {
            report.files = 1;
            report.bytes = n;
        }
        Err(Error::Cancelled) => return Err(Error::Cancelled),
        Err(e) => report.errors.push(format!("{}: {e}", meta.path)),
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
    if index != 0 {
        return Err(Error::Corrupt("Entry index out of range".into()));
    }
    let (stream, _, _) = open_stream(path)?;
    let mut dec = single_decoder(kind, Box::new(BufReader::new(stream)))?;
    copy_with_progress(&mut dec, out, progress)?;
    Ok(())
}
