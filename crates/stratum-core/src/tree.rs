//! Folder view over the flat entry list of an archive (archives may contain implicit
//! folders that exist only as path prefixes).

use std::collections::{BTreeSet, HashMap};

use crate::model::{Entry, NaiveDateTime};
use crate::pathsafe::normalize_entry_path;

/// One row in the browser: a file, or a folder.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeItem {
    pub name: String,
    /// Full path inside the archive ('/' separated).
    pub full_path: String,
    pub is_dir: bool,
    /// For folders: total size of everything below.
    pub size: u64,
    /// For folders: total packed size of everything below.
    pub packed: u64,
    pub modified: Option<NaiveDateTime>,
    /// Files: the entry is encrypted. Folders: something below is encrypted.
    pub encrypted: bool,
    pub crc: Option<u32>,
    /// Index of the entry itself (None for implicit folders).
    pub entry_index: Option<usize>,
}

pub struct ArchiveTree<'a> {
    entries: &'a [Entry],
}

impl<'a> ArchiveTree<'a> {
    pub fn new(entries: &'a [Entry]) -> Self {
        Self { entries }
    }

    /// Items directly inside `folder` ("" = root), folders first, each group sorted by name
    /// case-insensitively. Folder matching is case-insensitive.
    pub fn list(&self, folder: &str) -> Vec<TreeItem> {
        let folder = normalize_entry_path(folder);
        let prefix_lower = if folder.is_empty() {
            String::new()
        } else {
            format!("{}/", folder.to_ascii_lowercase())
        };

        let mut folders: HashMap<String, TreeItem> = HashMap::new();
        let mut files: Vec<TreeItem> = Vec::new();

        for e in self.entries {
            let norm = normalize_entry_path(&e.path);
            if norm.len() <= prefix_lower.len() {
                continue;
            }
            let norm_lower = norm.to_ascii_lowercase();
            if !norm_lower.starts_with(&prefix_lower) {
                continue;
            }

            let rest = &norm[prefix_lower.len()..];
            if let Some(slash) = rest.find('/') {
                let name = &rest[..slash];
                let key = name.to_ascii_lowercase();
                let full_path = if folder.is_empty() {
                    name.to_string()
                } else {
                    format!("{folder}/{name}")
                };
                let item = folders.entry(key).or_insert_with(|| TreeItem {
                    name: name.to_string(),
                    full_path,
                    is_dir: true,
                    size: 0,
                    packed: 0,
                    modified: None,
                    encrypted: false,
                    crc: None,
                    entry_index: None,
                });
                if !e.is_dir {
                    item.size = item.size.saturating_add(e.size);
                    item.packed = item.packed.saturating_add(e.packed);
                }
                if e.encrypted {
                    item.encrypted = true;
                }
            } else if e.is_dir {
                let name = rest;
                let key = name.to_ascii_lowercase();
                let full_path = if folder.is_empty() {
                    name.to_string()
                } else {
                    format!("{folder}/{name}")
                };
                let item = folders.entry(key).or_insert_with(|| TreeItem {
                    name: name.to_string(),
                    full_path,
                    is_dir: true,
                    size: 0,
                    packed: 0,
                    modified: e.modified,
                    encrypted: e.encrypted,
                    crc: None,
                    entry_index: Some(e.index),
                });
                if item.modified.is_none() {
                    item.modified = e.modified;
                }
                if item.entry_index.is_none() {
                    item.entry_index = Some(e.index);
                }
            } else {
                files.push(TreeItem {
                    name: rest.to_string(),
                    full_path: norm,
                    is_dir: false,
                    size: e.size,
                    packed: e.packed,
                    modified: e.modified,
                    encrypted: e.encrypted,
                    crc: e.crc,
                    entry_index: Some(e.index),
                });
            }
        }

        let mut folder_vec: Vec<TreeItem> = folders.into_values().collect();
        folder_vec.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        files.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        folder_vec.extend(files);
        folder_vec
    }

    /// Entry indexes covered by the given archive paths: a file itself, a folder with its own
    /// entry (if any) and everything below it. Result is sorted and de-duplicated.
    pub fn indexes_under(&self, paths: &[&str]) -> Vec<usize> {
        let mut set = BTreeSet::new();
        let targets: Vec<String> = paths
            .iter()
            .map(|p| normalize_entry_path(p).to_ascii_lowercase())
            .filter(|p| !p.is_empty())
            .collect();

        for e in self.entries {
            let norm = normalize_entry_path(&e.path).to_ascii_lowercase();
            for t in &targets {
                if norm == *t || (norm.starts_with(t.as_str()) && norm.as_bytes().get(t.len()) == Some(&b'/')) {
                    set.insert(e.index);
                    break;
                }
            }
        }
        set.into_iter().collect()
    }

    /// True for "" and for any folder that exists explicitly or implicitly.
    pub fn folder_exists(&self, folder: &str) -> bool {
        let folder = normalize_entry_path(folder);
        if folder.is_empty() {
            return true;
        }
        let target = folder.to_ascii_lowercase();
        let prefix = format!("{target}/");
        self.entries.iter().any(|e| {
            let norm = normalize_entry_path(&e.path).to_ascii_lowercase();
            norm.starts_with(&prefix) || (e.is_dir && norm == target)
        })
    }

    /// Every folder path in the archive (explicit and implicit), sorted, for a folder tree.
    pub fn all_folders(&self) -> Vec<String> {
        let mut seen: HashMap<String, String> = HashMap::new();
        for e in self.entries {
            let norm = normalize_entry_path(&e.path);
            if norm.is_empty() {
                continue;
            }
            let parts: Vec<&str> = norm.split('/').collect();
            let dir_depth = if e.is_dir { parts.len() } else { parts.len().saturating_sub(1) };
            let mut acc = String::new();
            for part in &parts[..dir_depth] {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                seen.entry(acc.to_ascii_lowercase()).or_insert_with(|| acc.clone());
            }
        }
        let mut out: Vec<String> = seen.into_values().collect();
        out.sort_by(|a, b| a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase()));
        out
    }
}
