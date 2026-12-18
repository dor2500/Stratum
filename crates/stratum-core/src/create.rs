use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::formats::{sevenz, tar, zip};
use crate::model::{ArchiveKind, CreateFormat, CreateOptions, Progress};

/// Creates a new archive at `archive` from files and folders on disk.
pub fn create(
    sources: &[PathBuf],
    archive: &Path,
    opts: &CreateOptions,
    progress: &mut dyn Progress,
) -> Result<Vec<PathBuf>> {
    if let Some(parent) = archive.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| Error::File {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
    }

    match opts.format {
        CreateFormat::Zip => zip::create(sources, archive, opts, progress)?,
        CreateFormat::SevenZip => sevenz::create(sources, archive, opts, progress)?,
        CreateFormat::Tar => tar::create(sources, archive, ArchiveKind::Tar, opts, progress)?,
        CreateFormat::TarGz => tar::create(sources, archive, ArchiveKind::TarGz, opts, progress)?,
        CreateFormat::TarXz => tar::create(sources, archive, ArchiveKind::TarXz, opts, progress)?,
    }

    if opts.volume_size == 0 {
        return Ok(vec![archive.to_path_buf()]);
    }

    split_into_volumes(archive, opts.volume_size, progress)
}

fn split_into_volumes(
    archive: &Path,
    volume_size: u64,
    progress: &mut dyn Progress,
) -> Result<Vec<PathBuf>> {
    let mut created = Vec::new();
    let res: Result<()> = (|| {
        let mut src = File::open(archive).map_err(|e| Error::File {
            path: archive.to_path_buf(),
            source: e,
        })?;
        let total = src.metadata()?.len();
        if total == 0 {
            let part = PathBuf::from(format!("{}.001", archive.display()));
            fs::rename(archive, &part)?;
            created.push(part);
            return Ok(());
        }

        let mut buf = vec![0u8; 256 * 1024];
        let mut pos = 0u64;
        for number in 1u32.. {
            if pos >= total {
                break;
            }
            if number > 999 {
                return Err(Error::Other(
                    "The volume size is too small: more than 999 volumes would be needed.".into(),
                ));
            }
            let part_path = PathBuf::from(format!("{}.{number:03}", archive.display()));
            let mut part = File::create(&part_path).map_err(|e| Error::File {
                path: part_path.clone(),
                source: e,
            })?;
            created.push(part_path);

            let mut remaining = volume_size;
            while remaining > 0 {
                if progress.cancelled() {
                    return Err(Error::Cancelled);
                }
                let want = buf.len().min(remaining as usize);
                let n = src.read(&mut buf[..want])?;
                if n == 0 {
                    break;
                }
                part.write_all(&buf[..n])?;
                remaining -= n as u64;
                pos += n as u64;
            }
        }
        drop(src);
        let _ = fs::remove_file(archive);
        Ok(())
    })();

    if let Err(e) = res {
        for p in &created {
            let _ = fs::remove_file(p);
        }
        return Err(e);
    }

    Ok(created)
}
