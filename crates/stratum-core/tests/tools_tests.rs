use std::fs;
use std::io::Write;
use std::path::Path;

use stratum_core::tools::{self, SfxConfig};
use stratum_core::{create, Archive, CreateFormat, CreateOptions, ExtractOptions, NoProgress};

fn sample_tree(root: &Path) -> Vec<std::path::PathBuf> {
    let d = root.join("data");
    fs::create_dir_all(d.join("sub")).unwrap();
    fs::write(d.join("a.txt"), "alpha ".repeat(500)).unwrap();
    fs::write(d.join("sub").join("b.txt"), "bravo ".repeat(800)).unwrap();
    fs::write(d.join("c.bin"), (0..20000u32).map(|i| (i * 7 % 251) as u8).collect::<Vec<_>>()).unwrap();
    vec![d]
}

fn zip_of(root: &Path) -> std::path::PathBuf {
    let src = sample_tree(root);
    let z = root.join("t.zip");
    create(&src, &z, &CreateOptions::default(), &mut NoProgress).unwrap();
    z
}

#[test]
fn repair_intact_zip_keeps_everything() {
    let t = tempfile::tempdir().unwrap();
    let z = zip_of(t.path());
    let out = tools::repair_output_path(&z);
    assert_eq!(out.file_name().unwrap(), "rebuilt.t.zip");
    let rep = tools::repair(&z, &out, None, &mut NoProgress).unwrap();
    assert!(rep.failed.is_empty(), "{:?}", rep.failed);
    let arc = Archive::open(&out, None).unwrap();
    assert!(arc.test(&mut NoProgress).unwrap().errors.is_empty());
    assert_eq!(arc.entries().iter().filter(|e| !e.is_dir).count(), 3);
}

#[test]
fn repair_zip_with_destroyed_central_directory() {
    let t = tempfile::tempdir().unwrap();
    let z = zip_of(t.path());
    let mut bytes = fs::read(&z).unwrap();
    // wipe the central directory and end record
    let cd = bytes.windows(4).position(|w| w == [b'P', b'K', 1, 2]).unwrap();
    for b in &mut bytes[cd..] {
        *b = 0;
    }
    let broken = t.path().join("broken.zip");
    fs::write(&broken, &bytes).unwrap();
    assert!(Archive::open(&broken, None).is_err());

    let out = tools::repair_output_path(&broken);
    let rep = tools::repair(&broken, &out, None, &mut NoProgress).unwrap();
    assert!(rep.scanned);
    let arc = Archive::open(&out, None).unwrap();
    let files: Vec<_> = arc.entries().iter().filter(|e| !e.is_dir).map(|e| e.path.clone()).collect();
    assert_eq!(files.len(), 3, "{files:?} {:?}", rep.failed);
    assert!(arc.test(&mut NoProgress).unwrap().errors.is_empty());
}

#[test]
fn repair_zip_with_damaged_file_data_drops_only_that_file() {
    let t = tempfile::tempdir().unwrap();
    let z = zip_of(t.path());
    let mut bytes = fs::read(&z).unwrap();
    let cd = bytes.windows(4).position(|w| w == [b'P', b'K', 1, 2]).unwrap();
    for b in &mut bytes[cd..] {
        *b = 0;
    }
    // corrupt the data of the first file
    let mut first = 0;
    let (nlen, xlen) = loop {
        first += bytes[first..].windows(4).position(|w| w == [b'P', b'K', 3, 4]).unwrap();
        let nlen = u16::from_le_bytes([bytes[first + 26], bytes[first + 27]]) as usize;
        let xlen = u16::from_le_bytes([bytes[first + 28], bytes[first + 29]]) as usize;
        if bytes[first + 30 + nlen - 1] != b'/' {
            break (nlen, xlen);
        }
        first += 4;
    };
    let data = first + 30 + nlen + xlen;
    for b in &mut bytes[data + 5..data + 25] {
        *b ^= 0x5A;
    }
    let broken = t.path().join("broken2.zip");
    fs::write(&broken, &bytes).unwrap();
    let out = t.path().join("fixed.zip");
    let rep = tools::repair(&broken, &out, None, &mut NoProgress).unwrap();
    assert_eq!(rep.failed.len(), 1, "{:?}", rep.failed);
    let arc = Archive::open(&out, None).unwrap();
    assert_eq!(arc.entries().iter().filter(|e| !e.is_dir).count(), 2);
}

#[test]
fn convert_zip_to_7z_and_tar_gz() {
    let t = tempfile::tempdir().unwrap();
    let z = zip_of(t.path());
    for format in [CreateFormat::SevenZip, CreateFormat::TarGz] {
        let out = t.path().join(format!("conv{}", format.extension()));
        let opts = CreateOptions { format, ..Default::default() };
        tools::convert(&z, None, &out, &opts, &mut NoProgress).unwrap();
        let arc = Archive::open(&out, None).unwrap();
        assert_eq!(arc.entries().iter().filter(|e| !e.is_dir).count(), 3);
        assert!(arc.entries().iter().any(|e| e.path == "data/sub/b.txt"));
    }
}

#[test]
fn sfx_config_round_trip() {
    let c = SfxConfig {
        title: "Setup".into(),
        text: "Hello".into(),
        path: "%LOCALAPPDATA%\\App".into(),
        setup: "App.exe --install".into(),
        silent: true,
        overwrite: true,
        localized: vec![("Title.he".into(), "התקנה".into()), ("Text.he".into(), "שלום".into())],
    };
    assert_eq!(SfxConfig::from_comment(&c.to_comment()), Some(c));
    assert_eq!(SfxConfig::from_comment("just a comment"), None);
}

#[test]
fn sfx_exe_is_still_a_readable_zip() {
    let t = tempfile::tempdir().unwrap();
    let z = zip_of(t.path());
    let stub = t.path().join("stub.exe");
    let mut f = fs::File::create(&stub).unwrap();
    f.write_all(b"MZ").unwrap();
    f.write_all(&vec![0x90u8; 150_000]).unwrap();
    drop(f);
    let exe = t.path().join("out.exe");
    let cfg = SfxConfig { title: "T".into(), ..Default::default() };
    tools::make_sfx(&stub, &z, &exe, &cfg).unwrap();

    let file = fs::File::open(&exe).unwrap();
    let mut za = zip::ZipArchive::new(file).unwrap();
    assert_eq!(SfxConfig::from_comment(&String::from_utf8_lossy(za.comment())).unwrap().title, "T");
    let mut s = String::new();
    std::io::Read::read_to_string(&mut za.by_name("data/a.txt").unwrap(), &mut s).unwrap();
    assert!(s.starts_with("alpha"));
}

#[test]
fn benchmark_runs() {
    let r = tools::benchmark(1, &mut NoProgress).unwrap();
    assert_eq!(r.len(), 2);
    assert!(r.iter().all(|b| b.pack_mbs > 0.0 && b.ratio < 100.0));
    let _ = ExtractOptions::default();
}
