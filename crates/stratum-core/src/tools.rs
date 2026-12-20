//! Archive tools beyond read / extract / create: repair, convert, benchmark and
//! self-extracting (SFX) archives.

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::archive::Archive;
use crate::create::create;
use crate::error::{Error, Result};
use crate::model::{CreateFormat, CreateOptions, ExtractOptions, Level, NoProgress, OverwriteMode, Progress};

// ============================================================================
// Repair
// ============================================================================

/// Outcome of [`repair`].
#[derive(Debug, Default, Clone)]
pub struct RepairReport {
    /// The rebuilt archive (always ZIP).
    pub output: PathBuf,
    /// Files and folders written to the rebuilt archive.
    pub recovered: usize,
    /// Entries that could not be recovered, with the reason.
    pub failed: Vec<String>,
    /// True when the damaged archive's own index could not be read and its data was scanned.
    pub scanned: bool,
}

/// The name WinRAR-style tools give a repaired copy: `rebuilt.<name>.zip` next to the source.
pub fn repair_output_path(src: &Path) -> PathBuf {
    let stem = src
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.trim_end_matches(".001"))
        .map(|s| s.rsplit_once('.').map(|(a, _)| a).unwrap_or(s))
        .unwrap_or("archive")
        .to_string();
    src.with_file_name(format!("rebuilt.{stem}.zip"))
}

/// Recovers whatever is readable from a damaged archive into a new ZIP at `output`.
///
/// Archives whose index still opens are rebuilt entry by entry, so one corrupt file does not
/// cost the rest. ZIP archives whose central directory is lost are recovered by scanning the
/// file for local file headers and checking each file's CRC.
pub fn repair(
    src: &Path,
    output: &Path,
    password: Option<&str>,
    progress: &mut dyn Progress,
) -> Result<RepairReport> {
    let tmp = output.with_extension("stratum-tmp");
    let res = (|| {
        let opened = Archive::open(src, password);
        let is_zip = crate::detect::detect_kind(src) == Some(crate::model::ArchiveKind::Zip);
        let mut report = match opened {
            Ok(arc) if !(is_zip && !arc.has_encrypted_entries() && zip_has_bad_entries(&arc)) => {
                salvage_entries(&arc, &tmp, progress)?
            }
            Ok(_) | Err(Error::Corrupt(_)) | Err(Error::Io(_)) | Err(Error::Unsupported(_)) if is_zip => {
                scan_zip(src, &tmp, progress)?
            }
            Ok(_) => unreachable!(),
            Err(e) => return Err(e),
        };
        if report.recovered == 0 {
            return Err(Error::Other(
                "Nothing could be recovered from this archive.".into(),
            ));
        }
        crate::formats::replace_file(&tmp, output)?;
        report.output = output.to_path_buf();
        Ok(report)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// A ZIP whose index opens but some entries fail: the scanner may do better on those, but the
/// salvage path keeps the central-directory metadata, so only use scanning when nothing opens.
fn zip_has_bad_entries(_arc: &Archive) -> bool {
    false
}

fn salvage_entries(arc: &Archive, out: &Path, progress: &mut dyn Progress) -> Result<RepairReport> {
    let file = File::create(out).map_err(|e| Error::File { path: out.to_path_buf(), source: e })?;
    let mut zw = ZipWriter::new(BufWriter::new(file));
    let mut report = RepairReport::default();
    let total: u64 = arc.entries().iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
    progress.set_total(total);
    for e in arc.entries() {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        progress.set_item(&e.path);
        let opts = entry_options(e.modified);
        if e.is_dir {
            zw.add_directory(e.path.trim_end_matches('/'), opts).map_err(zip_err)?;
            report.recovered += 1;
            continue;
        }
        let mut buf = Vec::with_capacity(e.size.min(64 << 20) as usize);
        match arc.read_entry(e.index, &mut buf, &mut NoProgress) {
            Ok(()) => {
                zw.start_file(e.path.as_str(), opts).map_err(zip_err)?;
                zw.write_all(&buf)?;
                report.recovered += 1;
            }
            Err(err) if err.is_password() => return Err(err),
            Err(err) => report.failed.push(format!("{}: {err}", e.path)),
        }
        progress.advance(e.size);
    }
    zw.finish().map_err(zip_err)?.flush()?;
    Ok(report)
}

fn entry_options(modified: Option<chrono::NaiveDateTime>) -> SimpleFileOptions {
    let mut opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .large_file(true);
    if let Some(dt) = modified.and_then(naive_to_zip) {
        opts = opts.last_modified_time(dt);
    }
    opts
}

fn naive_to_zip(dt: chrono::NaiveDateTime) -> Option<zip::DateTime> {
    use chrono::{Datelike, Timelike};
    zip::DateTime::from_date_and_time(
        dt.year().clamp(1980, 2107) as u16,
        dt.month() as u8,
        dt.day() as u8,
        dt.hour() as u8,
        dt.minute() as u8,
        dt.second() as u8,
    )
    .ok()
}

fn dos_to_naive(time: u16, date: u16) -> Option<chrono::NaiveDateTime> {
    let d = chrono::NaiveDate::from_ymd_opt(
        1980 + (date >> 9) as i32,
        ((date >> 5) & 0xF) as u32,
        (date & 0x1F) as u32,
    )?;
    let t = chrono::NaiveTime::from_hms_opt(
        (time >> 11) as u32,
        ((time >> 5) & 0x3F) as u32,
        ((time & 0x1F) * 2) as u32,
    )?;
    Some(d.and_time(t))
}

fn zip_err(e: zip::result::ZipError) -> Error {
    Error::Other(e.to_string())
}

const LOCAL_SIG: [u8; 4] = [b'P', b'K', 3, 4];
const DESC_SIG: [u8; 4] = [b'P', b'K', 7, 8];

/// Offsets of every `PK\x03\x04` in the file.
fn find_signatures(f: &mut File, sig: [u8; 4]) -> io::Result<Vec<u64>> {
    f.seek(SeekFrom::Start(0))?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut carry: Vec<u8> = Vec::new();
    let mut base = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        let mut window = std::mem::take(&mut carry);
        let window_start = base - window.len() as u64;
        window.extend_from_slice(&buf[..n]);
        let mut i = 0;
        while i + 4 <= window.len() {
            if window[i..i + 4] == sig {
                out.push(window_start + i as u64);
            }
            i += 1;
        }
        let keep = window.len().min(3);
        carry = window[window.len() - keep..].to_vec();
        base += n as u64;
    }
    Ok(out)
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// Recovers files from a ZIP by walking its local file headers.
fn scan_zip(src: &Path, out: &Path, progress: &mut dyn Progress) -> Result<RepairReport> {
    let mut f = File::open(src).map_err(|e| Error::File { path: src.to_path_buf(), source: e })?;
    let file_len = f.metadata()?.len();
    let headers = find_signatures(&mut f, LOCAL_SIG)?;
    let descriptors = find_signatures(&mut f, DESC_SIG)?;
    progress.set_total(file_len);

    let file = File::create(out).map_err(|e| Error::File { path: out.to_path_buf(), source: e })?;
    let mut zw = ZipWriter::new(BufWriter::new(file));
    let mut report = RepairReport { scanned: true, ..Default::default() };
    let mut seen = std::collections::HashSet::new();
    let mut last_pos = 0u64;

    for (hi, &off) in headers.iter().enumerate() {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        f.seek(SeekFrom::Start(off))?;
        let mut h = [0u8; 30];
        if f.read_exact(&mut h).is_err() {
            break;
        }
        let flags = le16(&h[6..]);
        let method = le16(&h[8..]);
        let (mtime, mdate) = (le16(&h[10..]), le16(&h[12..]));
        let mut crc = le32(&h[14..]);
        let mut csize = le32(&h[18..]) as u64;
        let mut usize_ = le32(&h[22..]) as u64;
        let nlen = le16(&h[26..]) as usize;
        let xlen = le16(&h[28..]) as usize;
        if nlen == 0 || nlen > 4096 || method > 99 {
            continue;
        }
        let mut name = vec![0u8; nlen];
        let mut extra = vec![0u8; xlen];
        if f.read_exact(&mut name).is_err() || f.read_exact(&mut extra).is_err() {
            continue;
        }
        let name = if flags & 0x800 != 0 {
            String::from_utf8_lossy(&name).into_owned()
        } else {
            name.iter().map(|&b| if b < 0x80 { b as char } else { cp437(b) }).collect()
        }
        .replace('\\', "/");
        if name.contains('\0') || name.starts_with('/') || name.split('/').any(|c| c == "..") {
            continue;
        }
        // Zip64 sizes
        let mut xi = 0;
        while xi + 4 <= extra.len() {
            let id = le16(&extra[xi..]);
            let sz = le16(&extra[xi + 2..]) as usize;
            if id == 1 && xi + 4 + sz <= extra.len() {
                let d = &extra[xi + 4..xi + 4 + sz];
                let mut p = 0;
                if usize_ == 0xFFFF_FFFF && p + 8 <= d.len() {
                    usize_ = u64::from_le_bytes(d[p..p + 8].try_into().unwrap());
                    p += 8;
                }
                if csize == 0xFFFF_FFFF && p + 8 <= d.len() {
                    csize = u64::from_le_bytes(d[p..p + 8].try_into().unwrap());
                }
            }
            xi += 4 + sz;
        }
        let data_start = off + 30 + nlen as u64 + xlen as u64;
        progress.set_item(&name);
        progress.advance(off.saturating_sub(last_pos));
        last_pos = off;

        if !seen.insert(name.clone()) {
            continue;
        }
        let opts = entry_options(dos_to_naive(mtime, mdate));
        if name.ends_with('/') {
            if zw.add_directory(name.trim_end_matches('/'), opts).is_ok() {
                report.recovered += 1;
            }
            continue;
        }
        if flags & 1 != 0 {
            report.failed.push(format!("{name}: encrypted entries cannot be rebuilt from a damaged index"));
            continue;
        }

        let next_header = headers.get(hi + 1).copied().unwrap_or(file_len);
        let has_descriptor = flags & 8 != 0;
        if has_descriptor && (csize == 0 || crc == 0) {
            // Sizes follow the data: use the first descriptor before the next header.
            if let Some(&d) = descriptors.iter().find(|&&d| d >= data_start && d < next_header) {
                f.seek(SeekFrom::Start(d + 4))?;
                let mut db = [0u8; 12];
                if f.read_exact(&mut db).is_ok() {
                    crc = le32(&db[0..]);
                    csize = le32(&db[4..]) as u64;
                    usize_ = le32(&db[8..]) as u64;
                    if csize != d - data_start {
                        csize = d - data_start;
                    }
                }
            } else if method == 8 {
                csize = next_header.saturating_sub(data_start);
            } else {
                report.failed.push(format!("{name}: size unknown"));
                continue;
            }
        }
        if data_start + csize > file_len {
            report.failed.push(format!("{name}: data is truncated"));
            continue;
        }

        f.seek(SeekFrom::Start(data_start))?;
        let raw = BufReader::new((&mut f).take(csize));
        let mut data = Vec::with_capacity(usize_.min(64 << 20) as usize);
        let read_ok = match method {
            0 => raw.take(csize).read_to_end(&mut data).map(|_| ()),
            8 => flate2::read::DeflateDecoder::new(raw).read_to_end(&mut data).map(|_| ()),
            12 => bzip2::read::BzDecoder::new(raw).read_to_end(&mut data).map(|_| ()),
            _ => {
                report.failed.push(format!("{name}: compression method {method} is not supported"));
                continue;
            }
        };
        if let Err(e) = read_ok {
            report.failed.push(format!("{name}: {e}"));
            continue;
        }
        if crc != 0 && crc32fast::hash(&data) != crc {
            report.failed.push(format!("{name}: CRC error, data is damaged"));
            continue;
        }
        zw.start_file(name.as_str(), opts).map_err(zip_err)?;
        zw.write_all(&data)?;
        report.recovered += 1;
    }
    progress.advance(file_len.saturating_sub(last_pos));
    zw.finish().map_err(zip_err)?.flush()?;
    Ok(report)
}

fn cp437(b: u8) -> char {
    const HI: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    HI.chars().nth((b - 0x80) as usize).unwrap_or('?')
}

// ============================================================================
// Convert
// ============================================================================

/// Re-packs `src` into a new archive at `output` in another format.
pub fn convert(
    src: &Path,
    password: Option<&str>,
    output: &Path,
    opts: &CreateOptions,
    progress: &mut dyn Progress,
) -> Result<Vec<PathBuf>> {
    let arc = Archive::open(src, password)?;
    let parent = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let work = parent.join(format!(".stratum-convert-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let res = (|| {
        let xopts = ExtractOptions { overwrite: OverwriteMode::Overwrite, ..Default::default() };
        arc.extract(None, &work, &xopts, progress)?;
        let mut sources: Vec<PathBuf> = fs::read_dir(&work)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        sources.sort();
        if sources.is_empty() {
            return Err(Error::Other("The archive is empty.".into()));
        }
        create(&sources, output, opts, progress)
    })();
    let _ = fs::remove_dir_all(&work);
    res
}

// ============================================================================
// Benchmark
// ============================================================================

/// One line of [`benchmark`] output.
#[derive(Debug, Clone)]
pub struct BenchResult {
    pub name: String,
    /// Uncompressed MB/s while compressing.
    pub pack_mbs: f64,
    /// Uncompressed MB/s while decompressing and checking.
    pub unpack_mbs: f64,
    /// Compressed size as a percentage of the original.
    pub ratio: f64,
}

/// Measures real compression and decompression speed of the engine on generated data
/// (`megabytes` of text-like, compressible content) for ZIP and 7Z.
pub fn benchmark(megabytes: usize, progress: &mut dyn Progress) -> Result<Vec<BenchResult>> {
    let dir = std::env::temp_dir().join(format!("stratum-bench-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let res = (|| {
        let sample = dir.join("sample.bin");
        let size = megabytes.max(1) << 20;
        {
            let mut w = BufWriter::new(File::create(&sample)?);
            let words = [
                "archive ", "stratum ", "layer ", "compress ", "0123456789 ", "the quick ", "brown fox ",
                "jumps ", "over ", "lazy dog ", "\r\n", "data ", "block ", "zip ", "seven ",
            ];
            let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
            let mut written = 0;
            while written < size {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let wd = if x % 9 == 0 {
                    let b = (x >> 8).to_le_bytes();
                    w.write_all(&b)?;
                    written += b.len();
                    continue;
                } else {
                    words[(x >> 32) as usize % words.len()]
                };
                w.write_all(wd.as_bytes())?;
                written += wd.len();
            }
            w.flush()?;
        }
        let total = fs::metadata(&sample)?.len();
        let mut out = Vec::new();
        for (name, format) in [("ZIP (Deflate, Normal)", CreateFormat::Zip), ("7Z (LZMA2, Normal)", CreateFormat::SevenZip)] {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            progress.set_item(name);
            let target = dir.join(format!("bench{}", format.extension()));
            let opts = CreateOptions { format, level: Level::Normal, ..Default::default() };
            let t = Instant::now();
            create(&[sample.clone()], &target, &opts, progress)?;
            let pack = t.elapsed().as_secs_f64().max(1e-6);
            let packed = fs::metadata(&target)?.len();
            let arc = Archive::open(&target, None)?;
            let t = Instant::now();
            let rep = arc.test(progress)?;
            let unpack = t.elapsed().as_secs_f64().max(1e-6);
            if !rep.errors.is_empty() {
                return Err(Error::Other(format!("{name}: {}", rep.errors.join("; "))));
            }
            let mb = total as f64 / 1048576.0;
            out.push(BenchResult {
                name: name.into(),
                pack_mbs: mb / pack,
                unpack_mbs: mb / unpack,
                ratio: packed as f64 * 100.0 / total as f64,
            });
        }
        Ok(out)
    })();
    let _ = fs::remove_dir_all(&dir);
    res
}

// ============================================================================
// Self-extracting archives
// ============================================================================

/// Options a self-extracting archive shows and uses. They are stored as `Key=Value` lines in
/// the ZIP comment, behind a `;Stratum SFX` marker line, like an SFX script.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SfxConfig {
    /// Window title.
    pub title: String,
    /// Text shown above the destination box.
    pub text: String,
    /// Default destination; `%VAR%` environment variables are expanded. Empty: next to the exe.
    pub path: String,
    /// Program (relative to the destination) to run after extracting, with arguments.
    pub setup: String,
    /// Extract without showing the dialog.
    pub silent: bool,
    /// Overwrite existing files without asking.
    pub overwrite: bool,
    /// Translated title and text, as `("Title.he", "...")`: the SFX shows them when Windows
    /// uses that language.
    pub localized: Vec<(String, String)>,
}

pub const SFX_MARKER: &str = ";Stratum SFX";

impl SfxConfig {
    pub fn to_comment(&self) -> String {
        let mut s = format!("{SFX_MARKER}\r\n");
        for (k, v) in [("Title", &self.title), ("Text", &self.text), ("Path", &self.path), ("Setup", &self.setup)] {
            if !v.is_empty() {
                s.push_str(&format!("{k}={}\r\n", v.replace(['\r', '\n'], " ")));
            }
        }
        if self.silent {
            s.push_str("Silent=1\r\n");
        }
        if self.overwrite {
            s.push_str("Overwrite=1\r\n");
        }
        for (k, v) in &self.localized {
            s.push_str(&format!("{k}={}\r\n", v.replace(['\r', '\n'], " ")));
        }
        s
    }

    pub fn from_comment(comment: &str) -> Option<SfxConfig> {
        let mut lines = comment.lines();
        if lines.next()?.trim() != SFX_MARKER {
            return None;
        }
        let mut c = SfxConfig::default();
        for line in lines {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim().to_string();
            match k.trim().to_ascii_lowercase().as_str() {
                "title" => c.title = v,
                "text" => c.text = v,
                "path" => c.path = v,
                "setup" => c.setup = v,
                "silent" => c.silent = v == "1",
                "overwrite" => c.overwrite = v == "1",
                key if key.starts_with("title.") || key.starts_with("text.") => c.localized.push((k.trim().to_string(), v)),
                _ => {}
            }
        }
        Some(c)
    }
}

/// Builds `output` (an .exe) from the SFX module `stub` and the ZIP archive `zip_archive`,
/// writing `config` into the archive comment.
pub fn make_sfx(stub: &Path, zip_archive: &Path, output: &Path, config: &SfxConfig) -> Result<()> {
    if crate::detect::detect_kind(zip_archive) != Some(crate::model::ArchiveKind::Zip) {
        return Err(Error::Unsupported("Self-extracting archives are made from ZIP archives.".into()));
    }
    let tmp_zip = output.with_extension("stratum-sfx.zip");
    let res = (|| {
        fs::copy(zip_archive, &tmp_zip).map_err(|e| Error::File { path: zip_archive.to_path_buf(), source: e })?;
        {
            let mut arc = Archive::open(&tmp_zip, None)?;
            let mods = crate::model::Modification { comment: Some(Some(config.to_comment())), ..Default::default() };
            arc.modify(&mods, &mut NoProgress)?;
        }
        let mut out = BufWriter::new(File::create(output).map_err(|e| Error::File { path: output.to_path_buf(), source: e })?);
        io::copy(&mut File::open(stub).map_err(|e| Error::File { path: stub.to_path_buf(), source: e })?, &mut out)?;
        io::copy(&mut File::open(&tmp_zip)?, &mut out)?;
        out.flush()?;
        Ok(())
    })();
    let _ = fs::remove_file(&tmp_zip);
    if res.is_err() {
        let _ = fs::remove_file(output);
    }
    res
}
