use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use stratum_core::{
    create, detect_kind, is_archive_path, mask, pathsafe, Archive, ArchiveKind, ArchiveTree,
    CreateFormat, CreateOptions, Error, ExtractOptions, Level, Modification, NoProgress,
    OverwriteMode, Progress, ReplaceDecision,
};
use tempfile::TempDir;

fn make_sample_tree(dir: &Path) -> Vec<PathBuf> {
    let a = dir.join("alpha.txt");
    fs::write(&a, b"hello stratum world").unwrap();
    let sub = dir.join("docs");
    fs::create_dir_all(sub.join("deep")).unwrap();
    fs::write(sub.join("readme.md"), b"# Stratum\nline 2\n").unwrap();
    fs::write(sub.join("deep").join("note.txt"), b"nested content").unwrap();
    vec![a, sub]
}

#[test]
fn round_trip_all_formats() {
    for fmt in CreateFormat::ALL {
        let tmp = TempDir::new().unwrap();
        let src_dir = tmp.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let sources = make_sample_tree(&src_dir);

        let arc_path = tmp.path().join(format!("out{}", fmt.extension()));
        let opts = CreateOptions {
            format: fmt,
            level: Level::Normal,
            ..Default::default()
        };
        let created = create(&sources, &arc_path, &opts, &mut NoProgress).unwrap();
        assert_eq!(created, vec![arc_path.clone()]);
        assert!(is_archive_path(&arc_path));

        let arc = Archive::open(&arc_path, None).unwrap();
        assert!(arc.entries().iter().any(|e| e.path == "alpha.txt"));
        assert!(arc.entries().iter().any(|e| e.path == "docs/deep/note.txt"));

        let out_dir = tmp.path().join("out");
        let rep = arc
            .extract(None, &out_dir, &ExtractOptions::default(), &mut NoProgress)
            .unwrap();
        assert!(rep.files >= 3);
        assert_eq!(fs::read_to_string(out_dir.join("alpha.txt")).unwrap(), "hello stratum world");
        assert_eq!(
            fs::read_to_string(out_dir.join("docs/deep/note.txt")).unwrap(),
            "nested content"
        );

        let test_rep = arc.test(&mut NoProgress).unwrap();
        assert!(test_rep.errors.is_empty());
        assert_eq!(test_rep.files, 3);
    }
}

#[test]
fn encrypted_zip_and_7z() {
    for fmt in [CreateFormat::Zip, CreateFormat::SevenZip] {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("secret.txt");
        fs::write(&src, b"top secret payload").unwrap();
        let arc_path = tmp.path().join(format!("enc{}", fmt.extension()));

        let opts = CreateOptions {
            format: fmt,
            level: Level::Fast,
            password: Some("hunter2".into()),
            encrypt_names: fmt == CreateFormat::SevenZip,
            ..Default::default()
        };
        create(&[src], &arc_path, &opts, &mut NoProgress).unwrap();

        if fmt == CreateFormat::SevenZip {
            // Encrypted headers: open without password must fail with PasswordRequired
            let err = Archive::open(&arc_path, None).err().unwrap();
            assert!(matches!(err, Error::PasswordRequired | Error::WrongPassword));
            let err_bad = Archive::open(&arc_path, Some("wrong")).err().unwrap();
            assert!(err_bad.is_password());
        } else {
            let arc_no_pw = Archive::open(&arc_path, None).unwrap();
            assert!(arc_no_pw.has_encrypted_entries());
            let err = arc_no_pw
                .extract(None, &tmp.path().join("x1"), &ExtractOptions::default(), &mut NoProgress)
                .unwrap_err();
            assert!(matches!(err, Error::PasswordRequired));
        }

        let mut arc = Archive::open(&arc_path, Some("hunter2")).unwrap();
        let out_dir = tmp.path().join("ok");
        arc.extract(None, &out_dir, &ExtractOptions::default(), &mut NoProgress)
            .unwrap();
        assert_eq!(fs::read_to_string(out_dir.join("secret.txt")).unwrap(), "top secret payload");

        arc.set_password(Some("wrong".into()));
        let err = arc
            .extract(None, &tmp.path().join("x2"), &ExtractOptions::default(), &mut NoProgress)
            .unwrap_err();
        assert!(err.is_password());
    }
}

#[test]
fn split_volumes_round_trip() {
    let tmp = TempDir::new().unwrap();
    let big = tmp.path().join("big.bin");
    let data: Vec<u8> = (0..10_000).map(|i| (i % 251) as u8).collect();
    fs::write(&big, &data).unwrap();

    let arc_base = tmp.path().join("split.zip");
    let opts = CreateOptions {
        format: CreateFormat::Zip,
        level: Level::Store,
        volume_size: 3000,
        ..Default::default()
    };
    let parts = create(&[big], &arc_base, &opts, &mut NoProgress).unwrap();
    assert!(parts.len() >= 3);
    assert!(parts[0].to_string_lossy().ends_with(".001"));

    // Open from part .002
    let mut arc = Archive::open(&parts[1], None).unwrap();
    assert_eq!(arc.kind(), ArchiveKind::Zip);
    assert!(arc.info().volumes >= 3);

    let out = tmp.path().join("out");
    arc.extract(None, &out, &ExtractOptions::default(), &mut NoProgress)
        .unwrap();
    assert_eq!(fs::read(out.join("big.bin")).unwrap(), data);

    // Modify on split archive must be Unsupported
    let err = arc.modify(&Modification::default(), &mut NoProgress).unwrap_err();
    assert!(matches!(err, Error::Unsupported(_)));
}

#[test]
fn modify_zip_7z_and_targz() {
    for fmt in [CreateFormat::Zip, CreateFormat::SevenZip, CreateFormat::TarGz] {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        let b = tmp.path().join("b.txt");
        let c = tmp.path().join("c.txt");
        fs::write(&a, b"aaa").unwrap();
        fs::write(&b, b"bbb").unwrap();
        fs::write(&c, b"ccc").unwrap();

        let arc_path = tmp.path().join(format!("mod{}", fmt.extension()));
        create(
            &[a, b],
            &arc_path,
            &CreateOptions {
                format: fmt,
                ..Default::default()
            },
            &mut NoProgress,
        )
        .unwrap();

        let mut arc = Archive::open(&arc_path, None).unwrap();
        let b_idx = arc.entries().iter().find(|e| e.path == "b.txt").unwrap().index;
        let mods = Modification {
            delete: vec![b_idx],
            rename: vec![("a.txt".into(), "renamed.txt".into())],
            add: vec![c],
            add_to_folder: "extra".into(),
            comment: if fmt == CreateFormat::Zip {
                Some(Some("Archive note".into()))
            } else {
                None
            },
            ..Default::default()
        };
        arc.modify(&mods, &mut NoProgress).unwrap();

        let paths: Vec<_> = arc.entries().iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"renamed.txt"), "paths: {paths:?}");
        assert!(paths.contains(&"extra/c.txt"), "paths: {paths:?}");
        assert!(!paths.contains(&"b.txt"), "paths: {paths:?}");
        if fmt == CreateFormat::Zip {
            assert_eq!(arc.info().comment.as_deref(), Some("Archive note"));
        }
    }
}

struct ScriptedReplace(Vec<ReplaceDecision>);
impl Progress for ScriptedReplace {
    fn ask_replace(
        &mut self,
        _existing: &Path,
        _new_size: u64,
        _new_time: Option<stratum_core::NaiveDateTime>,
    ) -> ReplaceDecision {
        if self.0.is_empty() {
            ReplaceDecision::No
        } else {
            self.0.remove(0)
        }
    }
}

#[test]
fn overwrite_modes_and_base_folder() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("sub/one.txt"), b"new1").unwrap();
    fs::write(src.join("sub/two.txt"), b"new2").unwrap();

    let arc_path = tmp.path().join("t.zip");
    create(&[src.join("sub")], &arc_path, &CreateOptions::default(), &mut NoProgress).unwrap();
    let arc = Archive::open(&arc_path, None).unwrap();

    let out = tmp.path().join("dest");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("one.txt"), b"old1").unwrap();
    fs::write(out.join("two.txt"), b"old2").unwrap();

    // Skip
    let rep = arc
        .extract(
            None,
            &out,
            &ExtractOptions {
                overwrite: OverwriteMode::Skip,
                base_folder: "sub".into(),
                ..Default::default()
            },
            &mut NoProgress,
        )
        .unwrap();
    assert_eq!(rep.skipped, 2);
    assert_eq!(fs::read_to_string(out.join("one.txt")).unwrap(), "old1");

    // Rename
    arc.extract(
        None,
        &out,
        &ExtractOptions {
            overwrite: OverwriteMode::Rename,
            base_folder: "sub".into(),
            ..Default::default()
        },
        &mut NoProgress,
    )
    .unwrap();
    assert!(out.join("one (2).txt").exists());

    // Ask -> YesToAll
    let mut ask = ScriptedReplace(vec![ReplaceDecision::YesToAll]);
    arc.extract(
        None,
        &out,
        &ExtractOptions {
            overwrite: OverwriteMode::Ask,
            base_folder: "sub".into(),
            ..Default::default()
        },
        &mut ask,
    )
    .unwrap();
    assert_eq!(fs::read_to_string(out.join("one.txt")).unwrap(), "new1");
    assert_eq!(fs::read_to_string(out.join("two.txt")).unwrap(), "new2");
}

#[test]
fn zip_slip_is_blocked() {
    let tmp = TempDir::new().unwrap();
    let arc_path = tmp.path().join("slip.zip");
    {
        let f = File::create(&arc_path).unwrap();
        let mut w = zip::ZipWriter::new(f);
        w.start_file("../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"evil").unwrap();
        w.start_file("good.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"good").unwrap();
        w.finish().unwrap();
    }

    let arc = Archive::open(&arc_path, None).unwrap();
    let out = tmp.path().join("out");
    let rep = arc
        .extract(None, &out, &ExtractOptions::default(), &mut NoProgress)
        .unwrap();
    assert_eq!(rep.files, 1);
    assert!(!rep.errors.is_empty());
    assert!(!tmp.path().join("evil.txt").exists());
    assert_eq!(fs::read_to_string(out.join("good.txt")).unwrap(), "good");
}

#[test]
fn test_detects_corrupt_zip_entry() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("data.txt");
    fs::write(&src, b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap();
    let arc_path = tmp.path().join("bad.zip");
    create(&[src], &arc_path, &CreateOptions::default(), &mut NoProgress).unwrap();

    // Flip a byte inside the compressed payload (around byte 45)
    let mut bytes = fs::read(&arc_path).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    fs::write(&arc_path, &bytes).unwrap();

    if let Ok(arc) = Archive::open(&arc_path, None) {
        let rep = arc.test(&mut NoProgress).unwrap();
        assert!(!rep.errors.is_empty(), "expected CRC/stream error");
    }
}

#[test]
fn tree_mask_and_pathsafe() {
    let entries = vec![
        stratum_core::Entry {
            index: 0,
            path: "docs/a.txt".into(),
            is_dir: false,
            size: 10,
            packed: 5,
            modified: None,
            encrypted: false,
            crc: None,
            method: None,
        },
        stratum_core::Entry {
            index: 1,
            path: "docs/sub/b.txt".into(),
            is_dir: false,
            size: 20,
            packed: 10,
            modified: None,
            encrypted: true,
            crc: None,
            method: None,
        },
    ];
    let tree = ArchiveTree::new(&entries);
    let root = tree.list("");
    assert_eq!(root.len(), 1);
    assert!(root[0].is_dir);
    assert_eq!(root[0].name, "docs");
    assert_eq!(root[0].size, 30);
    assert!(root[0].encrypted);
    assert!(tree.folder_exists("DOCS/sub"));
    assert_eq!(tree.indexes_under(&["docs"]), vec![0, 1]);
    assert_eq!(tree.all_folders(), vec!["docs", "docs/sub"]);

    assert!(mask::matches("readme", "*.*"));
    assert!(mask::matches("Report.PDF", "*.pdf"));
    assert!(!mask::matches("Report.txt", "*.pdf"));
    assert_eq!(mask::parse_list("*.txt; *.rs, a?.md"), vec!["*.txt", "*.rs", "a?.md"]);

    let dest = Path::new("C:\\dest");
    assert!(pathsafe::resolve_target(dest, "../x").is_none());
    assert!(pathsafe::resolve_target(dest, "C:\\x").is_none());
    assert_eq!(pathsafe::resolve_target(dest, "CON.txt").unwrap(), dest.join("_CON.txt"));
}

#[test]
fn rar_fixtures_plain_and_encrypted() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let plain = fixtures.join("plain.rar");
    let enc = fixtures.join("encrypted.rar");
    if !plain.exists() || !enc.exists() {
        return;
    }

    assert_eq!(detect_kind(&plain), Some(ArchiveKind::Rar));
    let arc = Archive::open(&plain, None).unwrap();
    assert!(arc.entries().iter().any(|e| e.path == "hello.txt"));
    let tmp = TempDir::new().unwrap();
    arc.extract(None, tmp.path(), &ExtractOptions::default(), &mut NoProgress)
        .unwrap();
    assert_eq!(fs::read_to_string(tmp.path().join("hello.txt")).unwrap().trim(), "hello rar");

    let err = Archive::open(&enc, None).err().unwrap();
    assert!(err.is_password());

    let arc_enc = Archive::open(&enc, Some("secret")).unwrap();
    let out2 = tmp.path().join("enc_out");
    arc_enc
        .extract(None, &out2, &ExtractOptions::default(), &mut NoProgress)
        .unwrap();
    assert_eq!(fs::read_to_string(out2.join("hello.txt")).unwrap().trim(), "hello rar");
}
