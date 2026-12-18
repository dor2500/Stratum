//! Generic split volumes: `name.ext.001`, `name.ext.002`, ... (the layout 7-Zip uses).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// For a path like `x.zip.001` / `x.zip.002`, returns all existing parts in order starting at
/// `.001`. Returns None when the path is not a numbered part.
pub fn volume_parts(path: &Path) -> Option<Vec<PathBuf>> {
    let ext = path.extension()?.to_str()?;
    if ext.len() != 3 || !ext.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let first = parent.join(format!("{stem}.001"));
    if !first.is_file() {
        return None;
    }
    let mut parts = Vec::new();
    for i in 1u32..=999 {
        let p = parent.join(format!("{stem}.{i:03}"));
        if p.is_file() {
            parts.push(p);
        } else {
            break;
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts)
    }
}

/// A read+seek view over a sequence of split volume files.
pub struct SplitReader {
    parts: Vec<(File, u64)>, // (file, start_offset)
    total_len: u64,
    pos: u64,
}

impl SplitReader {
    pub fn open(paths: &[PathBuf]) -> io::Result<Self> {
        let mut parts = Vec::with_capacity(paths.len());
        let mut offset = 0u64;
        for p in paths {
            let f = File::open(p)?;
            let len = f.metadata()?.len();
            parts.push((f, offset));
            offset += len;
        }
        Ok(Self {
            parts,
            total_len: offset,
            pos: 0,
        })
    }

    pub fn total_len(&self) -> u64 {
        self.total_len
    }
}

impl Read for SplitReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.total_len || buf.is_empty() {
            return Ok(0);
        }
        let idx = match self.parts.binary_search_by_key(&self.pos, |(_, off)| *off) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let part_end = if idx + 1 < self.parts.len() {
            self.parts[idx + 1].1
        } else {
            self.total_len
        };
        let (ref mut file, start) = self.parts[idx];
        let avail = (part_end - self.pos) as usize;
        let to_read = buf.len().min(avail);
        if to_read == 0 {
            return Ok(0);
        }
        file.seek(SeekFrom::Start(self.pos - start))?;
        let n = file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SplitReader {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let next: i64 = match style {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::End(n) => self.total_len as i64 + n,
            SeekFrom::Current(n) => self.pos as i64 + n,
        };
        if next < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = next as u64;
        Ok(self.pos)
    }
}
