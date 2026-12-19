//! Stratum archive engine.
//!
//! Everything the UI needs is re-exported from this file. The API is synchronous: the UI runs
//! long operations on a worker thread and passes a [`Progress`] implementation that reports
//! progress, answers "replace file?" questions and signals cancellation.
//!
//! Formats:
//! * read + extract + test: ZIP (incl. AES / ZipCrypto), 7Z (incl. AES, encrypted headers),
//!   TAR, TAR.GZ / TGZ, TAR.BZ2 / TBZ2, TAR.XZ / TXZ, single-file GZ / BZ2 / XZ, RAR / RAR5
//!   (incl. multi-volume and encrypted), and generic split volumes `name.ext.001`, `.002`, ...
//! * create: ZIP, 7Z, TAR, TAR.GZ, TAR.XZ (optionally split into `.001` volumes)
//! * modify (add / delete / rename / comment): ZIP, 7Z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ
//!   RAR is extract-only: its licence does not allow third-party tools to create RAR files.

#[cfg(windows)]
#[link(name = "advapi32")]
extern "C" {}

pub mod error;
pub mod mask;
pub mod model;
pub mod pathsafe;
pub mod split;
pub mod tree;
pub mod tools;

mod archive;
mod create;
mod detect;
mod extract;
mod formats;

pub use archive::Archive;
pub use create::create;
pub use detect::{detect_kind, is_archive_path, ARCHIVE_EXTENSIONS};
pub use error::{Error, Result};
pub use model::*;
pub use tree::{ArchiveTree, TreeItem};
