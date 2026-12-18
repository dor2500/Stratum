use std::path::{Path, PathBuf};

pub use chrono::NaiveDateTime;

/// The container format of an opened archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchiveKind {
    Zip,
    SevenZip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    /// A single gzip-compressed file (not a tar).
    Gzip,
    Bzip2,
    Xz,
    Rar,
}

impl ArchiveKind {
    /// Short upper-case name shown in the UI ("ZIP", "7Z", "TAR.GZ", "RAR", ...).
    pub fn display_name(self) -> &'static str {
        match self {
            ArchiveKind::Zip => "ZIP",
            ArchiveKind::SevenZip => "7Z",
            ArchiveKind::Tar => "TAR",
            ArchiveKind::TarGz => "TAR.GZ",
            ArchiveKind::TarBz2 => "TAR.BZ2",
            ArchiveKind::TarXz => "TAR.XZ",
            ArchiveKind::Gzip => "GZIP",
            ArchiveKind::Bzip2 => "BZIP2",
            ArchiveKind::Xz => "XZ",
            ArchiveKind::Rar => "RAR",
        }
    }

    /// Whether [`crate::Archive::modify`] is supported (add, delete, rename).
    pub fn can_modify(self) -> bool {
        matches!(
            self,
            ArchiveKind::Zip
                | ArchiveKind::SevenZip
                | ArchiveKind::Tar
                | ArchiveKind::TarGz
                | ArchiveKind::TarBz2
                | ArchiveKind::TarXz
        )
    }

    /// Whether the archive comment can be edited ([`Modification::comment`]).
    pub fn can_edit_comment(self) -> bool {
        matches!(self, ArchiveKind::Zip)
    }
}

/// Formats Stratum can create.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CreateFormat {
    #[default]
    Zip,
    SevenZip,
    Tar,
    TarGz,
    TarXz,
}

impl CreateFormat {
    pub const ALL: [CreateFormat; 5] = [
        CreateFormat::Zip,
        CreateFormat::SevenZip,
        CreateFormat::Tar,
        CreateFormat::TarGz,
        CreateFormat::TarXz,
    ];

    /// File extension including the dot: ".zip", ".7z", ".tar", ".tar.gz", ".tar.xz".
    pub fn extension(self) -> &'static str {
        match self {
            CreateFormat::Zip => ".zip",
            CreateFormat::SevenZip => ".7z",
            CreateFormat::Tar => ".tar",
            CreateFormat::TarGz => ".tar.gz",
            CreateFormat::TarXz => ".tar.xz",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            CreateFormat::Zip => "ZIP",
            CreateFormat::SevenZip => "7Z",
            CreateFormat::Tar => "TAR",
            CreateFormat::TarGz => "TAR.GZ",
            CreateFormat::TarXz => "TAR.XZ",
        }
    }

    pub fn supports_password(self) -> bool {
        matches!(self, CreateFormat::Zip | CreateFormat::SevenZip)
    }

    pub fn supports_encrypted_names(self) -> bool {
        matches!(self, CreateFormat::SevenZip)
    }

    pub fn supports_level(self) -> bool {
        !matches!(self, CreateFormat::Tar)
    }

    pub fn supports_solid(self) -> bool {
        matches!(self, CreateFormat::SevenZip)
    }

    pub fn supports_comment(self) -> bool {
        matches!(self, CreateFormat::Zip)
    }

    /// The format of an existing archive with this kind, if Stratum can write it.
    pub fn from_kind(kind: ArchiveKind) -> Option<CreateFormat> {
        match kind {
            ArchiveKind::Zip => Some(CreateFormat::Zip),
            ArchiveKind::SevenZip => Some(CreateFormat::SevenZip),
            ArchiveKind::Tar => Some(CreateFormat::Tar),
            ArchiveKind::TarGz => Some(CreateFormat::TarGz),
            ArchiveKind::TarXz => Some(CreateFormat::TarXz),
            _ => None,
        }
    }
}

/// Compression method, named like WinRAR's six levels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Level {
    Store,
    Fastest,
    Fast,
    #[default]
    Normal,
    Good,
    Best,
}

impl Level {
    pub const ALL: [Level; 6] = [Level::Store, Level::Fastest, Level::Fast, Level::Normal, Level::Good, Level::Best];

    pub fn display_name(self) -> &'static str {
        match self {
            Level::Store => "Store",
            Level::Fastest => "Fastest",
            Level::Fast => "Fast",
            Level::Normal => "Normal",
            Level::Good => "Good",
            Level::Best => "Best",
        }
    }
}

/// What to do when an extracted file already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OverwriteMode {
    /// Call [`Progress::ask_replace`] for every conflict.
    #[default]
    Ask,
    Overwrite,
    Skip,
    /// Keep both: the new file gets " (2)", " (3)", ... before its extension.
    Rename,
}

/// Answer to [`Progress::ask_replace`], mirroring WinRAR's "Confirm file replace" dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplaceDecision {
    Yes,
    YesToAll,
    No,
    NoToAll,
    Rename,
    Cancel,
}

/// One item stored in an archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Position in [`crate::Archive::entries`]; stable until the archive is modified.
    pub index: usize,
    /// Path with forward slashes, no leading or trailing separator.
    pub path: String,
    pub is_dir: bool,
    /// Uncompressed size in bytes (0 for folders).
    pub size: u64,
    /// Compressed size in bytes, or 0 when the format does not report it per file.
    pub packed: u64,
    /// Modification time in local time.
    pub modified: Option<NaiveDateTime>,
    pub encrypted: bool,
    pub crc: Option<u32>,
    /// Compression method name ("Deflate", "LZMA2", "Store", ...) when known.
    pub method: Option<String>,
}

/// Archive-wide facts shown by the Info dialog.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArchiveInfo {
    /// Total size of the archive file(s) on disk.
    pub physical_size: u64,
    /// Number of files the archive is stored in (1 unless multi-volume or split).
    pub volumes: usize,
    pub solid: bool,
    /// The file list itself is encrypted (7z "encrypt file names", RAR "-hp").
    pub encrypted_headers: bool,
    pub comment: Option<String>,
}

/// Options for [`crate::Archive::extract`].
#[derive(Debug, Clone, Default)]
pub struct ExtractOptions {
    pub overwrite: OverwriteMode,
    /// Folder inside the archive whose prefix is removed from the extracted paths, so items
    /// selected while browsing `docs/2024` land directly in the destination (WinRAR behaviour).
    /// Empty string = keep full paths.
    pub base_folder: String,
    /// Keep files that failed their CRC / decryption check instead of deleting them.
    pub keep_broken: bool,
}

/// Result of an extraction.
#[derive(Debug, Clone, Default)]
pub struct ExtractReport {
    pub files: usize,
    pub folders: usize,
    pub skipped: usize,
    pub bytes: u64,
    /// Non-fatal problems ("CRC failed in file ...", "Skipped unsafe path ...").
    pub errors: Vec<String>,
}

/// Result of [`crate::Archive::test`].
#[derive(Debug, Clone, Default)]
pub struct TestReport {
    pub files: usize,
    pub bytes: u64,
    /// One message per damaged file. Empty = archive is OK.
    pub errors: Vec<String>,
}

/// Changes applied by [`crate::Archive::modify`] in one rewrite of the archive.
#[derive(Debug, Clone, Default)]
pub struct Modification {
    /// Entry indexes to remove (the caller expands folders, see [`crate::ArchiveTree::indexes_under`]).
    pub delete: Vec<usize>,
    /// `(old, new)` path pairs. A pair matches an entry equal to `old` or below `old/`
    /// (so renaming a folder moves its contents); the matching prefix is replaced by `new`.
    pub rename: Vec<(String, String)>,
    /// Files and folders on disk to add (folders recursively). Existing entries with the
    /// same path are replaced.
    pub add: Vec<PathBuf>,
    /// Folder inside the archive that added items go into ("" = root).
    pub add_to_folder: String,
    /// Compression level for added items.
    pub level: Level,
    /// Password for newly added items (ZIP / 7Z). `None` = not encrypted.
    /// For 7z the whole archive is re-encoded, so this also applies to existing items.
    pub password: Option<String>,
    /// `Some(Some(text))` sets the comment, `Some(None)` removes it, `None` leaves it.
    pub comment: Option<Option<String>>,
}

/// Options for [`crate::create`].
#[derive(Debug, Clone, Default)]
pub struct CreateOptions {
    pub format: CreateFormat,
    pub level: Level,
    /// When set, contents are encrypted with AES-256 (ZIP and 7Z only).
    pub password: Option<String>,
    /// 7Z only: also encrypt the file list.
    pub encrypt_names: bool,
    /// 7Z only: compress all files as one solid block.
    pub solid: bool,
    /// When > 0 the archive is split into `name.001`, `name.002`, ... of this many bytes.
    pub volume_size: u64,
    /// File-name masks to leave out, e.g. `["*.tmp", "Thumbs.db"]` (see [`crate::mask`]).
    pub exclude: Vec<String>,
    /// ZIP only: archive comment.
    pub comment: Option<String>,
}

/// Progress sink and control channel for long operations, implemented by the UI.
///
/// All methods are called on the worker thread that runs the operation.
pub trait Progress {
    /// Total number of bytes the operation will process (uncompressed).
    fn set_total(&mut self, _bytes: u64) {}
    /// `bytes` more have been processed.
    fn advance(&mut self, _bytes: u64) {}
    /// The operation started working on this item (archive path or disk path).
    fn set_item(&mut self, _name: &str) {}
    /// Return true to stop as soon as possible; the operation then fails with
    /// [`crate::Error::Cancelled`]. Implementations may block here to pause.
    fn cancelled(&mut self) -> bool {
        false
    }
    /// An extracted file would replace `existing`. Only called with [`OverwriteMode::Ask`].
    fn ask_replace(&mut self, _existing: &Path, _new_size: u64, _new_time: Option<NaiveDateTime>) -> ReplaceDecision {
        ReplaceDecision::Yes
    }
}

/// A [`Progress`] that ignores everything and never cancels.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoProgress;

impl Progress for NoProgress {}

/// Convenience used by callers that need an owned path list.
pub fn to_paths<I: IntoIterator<Item = P>, P: AsRef<Path>>(items: I) -> Vec<PathBuf> {
    items.into_iter().map(|p| p.as_ref().to_path_buf()).collect()
}
