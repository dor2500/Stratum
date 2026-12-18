use std::io::Write;
use std::path::{Path, PathBuf};

use crate::detect;
use crate::error::{Error, Result};
use crate::formats::{rar, sevenz, single, tar, zip};
use crate::model::*;
use crate::split;

/// An opened archive: its entry list plus what is needed to read it again.
///
/// The archive file is not kept open between calls (so Explorer can still rename / delete
/// it); each operation re-opens it.
pub struct Archive {
    path: PathBuf,
    kind: ArchiveKind,
    entries: Vec<Entry>,
    info: ArchiveInfo,
    password: Option<String>,
}

impl Archive {
    /// Opens and lists an archive. `path` may be the first volume of a multi-volume RAR
    /// (`x.part1.rar`), any part of a split archive (`x.zip.001`), or a normal file.
    pub fn open(path: &Path, password: Option<&str>) -> Result<Archive> {
        let kind = detect::detect_kind(path)
            .ok_or_else(|| Error::Unsupported(format!("Unsupported archive format: {}", path.display())))?;

        let (entries, info) = match kind {
            ArchiveKind::Zip => zip::list(path)?,
            ArchiveKind::SevenZip => sevenz::list(path, password)?,
            ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
                tar::list(path, kind)?
            }
            ArchiveKind::Gzip | ArchiveKind::Bzip2 | ArchiveKind::Xz => single::list(path, kind)?,
            ArchiveKind::Rar => rar::list(path, password)?,
        };

        Ok(Archive {
            path: path.to_path_buf(),
            kind,
            entries,
            info,
            password: password.map(ToString::to_string),
        })
    }

    /// Lists the archive again (after it changed on disk), keeping the password.
    pub fn reload(&mut self) -> Result<()> {
        let reopened = Archive::open(&self.path, self.password.as_deref())?;
        self.kind = reopened.kind;
        self.entries = reopened.entries;
        self.info = reopened.info;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn kind(&self) -> ArchiveKind {
        self.kind
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    pub fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    /// Password used by later extract / test / read / modify calls.
    pub fn set_password(&mut self, password: Option<String>) {
        self.password = password;
    }

    /// True when at least one entry is encrypted (so a password will be needed to extract).
    pub fn has_encrypted_entries(&self) -> bool {
        self.entries.iter().any(|e| e.encrypted)
    }

    /// Extracts entries into `dest` (created if missing).
    pub fn extract(
        &self,
        indexes: Option<&[usize]>,
        dest: &Path,
        opts: &ExtractOptions,
        progress: &mut dyn Progress,
    ) -> Result<ExtractReport> {
        match self.kind {
            ArchiveKind::Zip => zip::extract(
                &self.path,
                self.password.as_deref(),
                &self.entries,
                indexes,
                dest,
                opts,
                progress,
            ),
            ArchiveKind::SevenZip => sevenz::extract(
                &self.path,
                self.password.as_deref(),
                &self.entries,
                indexes,
                dest,
                opts,
                progress,
            ),
            ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
                tar::extract(
                    &self.path,
                    self.kind,
                    &self.entries,
                    indexes,
                    dest,
                    opts,
                    progress,
                )
            }
            ArchiveKind::Gzip | ArchiveKind::Bzip2 | ArchiveKind::Xz => single::extract(
                &self.path,
                self.kind,
                &self.entries,
                indexes,
                dest,
                opts,
                progress,
            ),
            ArchiveKind::Rar => rar::extract(
                &self.path,
                self.password.as_deref(),
                &self.entries,
                indexes,
                dest,
                opts,
                progress,
            ),
        }
    }

    /// Decompresses every file and checks CRCs / decryption without writing anything.
    pub fn test(&self, progress: &mut dyn Progress) -> Result<TestReport> {
        match self.kind {
            ArchiveKind::Zip => {
                zip::test(&self.path, self.password.as_deref(), &self.entries, progress)
            }
            ArchiveKind::SevenZip => {
                sevenz::test(&self.path, self.password.as_deref(), &self.entries, progress)
            }
            ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
                tar::test(&self.path, self.kind, &self.entries, progress)
            }
            ArchiveKind::Gzip | ArchiveKind::Bzip2 | ArchiveKind::Xz => {
                single::test(&self.path, self.kind, &self.entries, progress)
            }
            ArchiveKind::Rar => {
                rar::test(&self.path, self.password.as_deref(), &self.entries, progress)
            }
        }
    }

    /// Writes the contents of one file entry to `out` (used for View and text search).
    pub fn read_entry(&self, index: usize, out: &mut dyn Write, progress: &mut dyn Progress) -> Result<()> {
        match self.kind {
            ArchiveKind::Zip => {
                zip::read_entry(&self.path, self.password.as_deref(), index, out, progress)
            }
            ArchiveKind::SevenZip => sevenz::read_entry(
                &self.path,
                self.password.as_deref(),
                &self.entries,
                index,
                out,
                progress,
            ),
            ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
                tar::read_entry(&self.path, self.kind, index, out, progress)
            }
            ArchiveKind::Gzip | ArchiveKind::Bzip2 | ArchiveKind::Xz => {
                single::read_entry(&self.path, self.kind, index, out, progress)
            }
            ArchiveKind::Rar => {
                rar::read_entry(&self.path, self.password.as_deref(), index, out, progress)
            }
        }
    }

    /// Applies deletions, renames, additions and comment changes in one rewrite of the
    /// archive file (written to a temporary file next to it, then swapped in), then reloads
    /// the entry list.
    pub fn modify(&mut self, changes: &Modification, progress: &mut dyn Progress) -> Result<()> {
        if !self.kind.can_modify() {
            return Err(Error::Unsupported(format!(
                "{} archives cannot be modified",
                self.kind.display_name()
            )));
        }
        if split::volume_parts(&self.path).is_some() || self.info.volumes > 1 {
            return Err(Error::Unsupported(
                "Split / multi-volume archives cannot be modified".into(),
            ));
        }

        match self.kind {
            ArchiveKind::Zip => zip::modify(
                &self.path,
                &self.entries,
                self.info.comment.as_deref(),
                changes,
                progress,
            )?,
            ArchiveKind::SevenZip => sevenz::modify(
                &self.path,
                self.password.as_deref(),
                &self.entries,
                changes,
                progress,
            )?,
            ArchiveKind::Tar | ArchiveKind::TarGz | ArchiveKind::TarBz2 | ArchiveKind::TarXz => {
                tar::modify(&self.path, self.kind, &self.entries, changes, progress)?
            }
            _ => unreachable!(),
        }

        if let Some(ref new_pw) = changes.password {
            self.password = Some(new_pw.clone());
        }
        self.reload()
    }
}
