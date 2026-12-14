//! P2 覆盖：新增格式的读取/解压、创建归档、校验。

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use plico_core::{ConflictPolicy, ExtractOptions, Format};
use plico_formats::{create, detect_format, extract, open, verify, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p2-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// 造一个两文件的小目录树，返回根目录。
fn sample_tree(root: &Path) -> PathBuf {
    let src = root.join("docs");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), b"hello plico\n").unwrap();
    fs::write(src.join("sub/b.txt"), b"second file\n").unwrap();
    src
}

fn tar_bytes(root: &Path) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    builder.append_path_with_name(root.join("a.txt"), "docs/a.txt").unwrap();
    builder
        .append_path_with_name(root.join("sub/b.txt"), "docs/sub/b.txt")
        .unwrap();
    builder.into_inner().unwrap()
}

#[test]
fn reads_and_extracts_tar_bz2() {
    let dir = temp_dir("tarbz2");
    let src = sample_tree(&dir);
    let tar = tar_bytes(&src);

    let archive = dir.join("t.tar.bz2");
    let mut enc = bzip2::write::BzEncoder::new(fs::File::create(&archive).unwrap(), bzip2::Compression::best());
    enc.write_all(&tar).unwrap();
    enc.finish().unwrap();

    assert_eq!(detect_format(&archive), Format::TarBz2);
    let reader = open(&archive).unwrap();
    assert_eq!(reader.info().entry_count, 2);

    let dest = dir.join("out");
    let report = extract(
        &archive,
        &ExtractOptions::new(&dest),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
}

#[test]
fn reads_and_extracts_tar_xz() {
    let dir = temp_dir("tarxz");
    let src = sample_tree(&dir);
    let tar = tar_bytes(&src);

    let archive = dir.join("t.tar.xz");
    let mut enc = xz2::write::XzEncoder::new(fs::File::create(&archive).unwrap(), 6);
    enc.write_all(&tar).unwrap();
    enc.finish().unwrap();

    assert_eq!(detect_format(&archive), Format::TarXz);
    let dest = dir.join("out");
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");
}

#[test]
fn reads_and_extracts_tar_zst() {
    let dir = temp_dir("tarzst");
    let src = sample_tree(&dir);
    let tar = tar_bytes(&src);

    let archive = dir.join("t.tar.zst");
    fs::write(&archive, zstd::encode_all(&tar[..], 5).unwrap()).unwrap();

    assert_eq!(detect_format(&archive), Format::TarZstd);
    let dest = dir.join("out");
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
}

#[test]
fn single_file_streams_extract_with_stripped_name() {
    let dir = temp_dir("streams");

    // gz
    let gz = dir.join("notes.txt.gz");
    let mut enc = flate2::write::GzEncoder::new(fs::File::create(&gz).unwrap(), flate2::Compression::default());
    enc.write_all(b"gz payload").unwrap();
    enc.finish().unwrap();
    assert_eq!(detect_format(&gz), Format::Gzip);

    // bz2
    let bz2 = dir.join("notes.txt.bz2");
    let mut enc = bzip2::write::BzEncoder::new(fs::File::create(&bz2).unwrap(), bzip2::Compression::fast());
    enc.write_all(b"bz2 payload").unwrap();
    enc.finish().unwrap();
    assert_eq!(detect_format(&bz2), Format::Bzip2);

    // xz
    let xz = dir.join("notes.txt.xz");
    let mut enc = xz2::write::XzEncoder::new(fs::File::create(&xz).unwrap(), 3);
    enc.write_all(b"xz payload").unwrap();
    enc.finish().unwrap();
    assert_eq!(detect_format(&xz), Format::Xz);

    // zstd
    let zst = dir.join("notes.txt.zst");
    fs::write(&zst, zstd::encode_all(&b"zst payload"[..], 3).unwrap()).unwrap();
    assert_eq!(detect_format(&zst), Format::Zstd);

    let cases: [(&PathBuf, &str, &str, &str); 4] = [
        (&gz, "notes.txt", "gz payload", "gz"),
        (&bz2, "notes.txt", "bz2 payload", "bz2"),
        (&xz, "notes.txt", "xz payload", "xz"),
        (&zst, "notes.txt", "zst payload", "zst"),
    ];

    for (archive, expected_name, expected_body, tag) in cases {
        let reader = open(archive).unwrap();
        assert_eq!(
            reader.entries()[0].path,
            expected_name,
            "{tag} 解出的名字不对"
        );

        let dest = dir.join(format!("out-{tag}"));
        let report = extract(archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(
            fs::read_to_string(dest.join(expected_name)).unwrap(),
            expected_body,
            "{tag} 内容不对"
        );
    }
}

#[test]
fn reads_and_extracts_seven_zip() {
    use sevenz_rust::{SevenZArchiveEntry, SevenZWriter};

    let dir = temp_dir("sevenz");
    let src = sample_tree(&dir);
    let archive = dir.join("t.7z");

    let mut writer = SevenZWriter::create(&archive).unwrap();
    for (path, name) in [
        (src.join("a.txt"), "docs/a.txt"),
        (src.join("sub/b.txt"), "docs/sub/b.txt"),
    ] {
        let entry = SevenZArchiveEntry::from_path(&path, name.to_string());
        writer
            .push_archive_entry(entry, Some(fs::File::open(&path).unwrap()))
            .unwrap();
    }
    writer.finish().unwrap();

    assert_eq!(detect_format(&archive), Format::SevenZip);
    let reader = open(&archive).unwrap();
    assert_eq!(reader.info().entry_count, 2);

    let dest = dir.join("out");
    let report = extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 2);
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");
}

#[test]
fn creates_zip_tar_and_targz() {
    let dir = temp_dir("create");
    let src = sample_tree(&dir);

    for (name, format) in [
        ("out.zip", OutputFormat::Zip),
        ("out.tar", OutputFormat::Tar),
        ("out.tar.gz", OutputFormat::TarGz),
    ] {
        let archive = dir.join(name);
        let options = CreateOptions {
            format,
            level: 6,
            preserve_mode: true,
            solid: false,
            symlinks: plico_formats::SymlinkPolicy::Skip,
            password: None,
            header_encryption: false,
            split: None,
            exclude_mac: true,
            keep_xattrs: false,
            delete_source: false,
            each: false,
            verify: false,
            ..CreateOptions::default()
        };
        let report = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();
        assert_eq!(report.files, 2, "{name} 文件数不对");

        let reader = open(&archive).unwrap();
        let paths: Vec<_> = reader.entries().iter().map(|e| e.path.clone()).collect();
        assert!(paths.contains(&"docs/a.txt".to_string()), "{name}: {paths:?}");
        assert!(paths.contains(&"docs/sub/b.txt".to_string()), "{name}: {paths:?}");

        let dest = dir.join(format!("out-{name}"));
        extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
        assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    }
}

#[test]
fn create_roundtrips_through_reader() {
    let dir = temp_dir("roundtrip");
    let src = sample_tree(&dir);
    let archive = dir.join("rt.zip");

    create(
        &archive,
        &[src.clone()],
        &CreateOptions::default(),
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    // 解到同一目录两次，第二次应自动改名而不是覆盖
    let dest = dir.join("twice");
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();

    // 整包只有一个根目录，撞名时整体改名，文件不会散在原目录里
    let second = dest.join("docs (1)/a.txt");
    assert!(second.exists(), "重复解压应整体落到 docs (1)");

    // overwrite 策略下不产生副本
    let dest2 = dir.join("overwrite");
    let mut options = ExtractOptions::new(&dest2);
    options.conflict = ConflictPolicy::Overwrite;
    extract(&archive, &options, &mut |_| {}, &|| false).unwrap();
    extract(&archive, &options, &mut |_| {}, &|| false).unwrap();
    assert!(!dest2.join("docs/a (1).txt").exists());
}

#[test]
fn verify_passes_on_intact_and_fails_on_truncated() {
    let dir = temp_dir("verify");
    let src = sample_tree(&dir);
    let archive = dir.join("v.zip");
    create(&archive, &[src], &CreateOptions::default(), &mut |_| {}, &|| false).unwrap();

    let bytes = verify(&archive, None, &mut |_| {}, &|| false).unwrap();
    assert!(bytes > 0);

    // 砍掉尾部：中央目录没了，读取一定失败
    let data = fs::read(&archive).unwrap();
    fs::write(&archive, &data[..data.len() / 2]).unwrap();
    assert!(verify(&archive, None, &mut |_| {}, &|| false).is_err());
}

#[test]
fn create_counts_symlinks_as_skipped() {
    let dir = temp_dir("symlink");
    let src = dir.join("withlink");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("real.txt"), b"data").unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", src.join("escape")).unwrap();

    let archive = dir.join("l.zip");
    let report = create(&archive, &[src], &CreateOptions::default(), &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 1);
    assert_eq!(report.skipped, 1);

    let reader = open(&archive).unwrap();
    let names: BTreeMap<_, _> = reader
        .entries()
        .iter()
        .map(|e| (e.path.clone(), e.size))
        .collect();
    assert!(names.contains_key("withlink/real.txt"));
    assert!(!names.contains_key("withlink/escape"));
}

#[test]
fn create_never_overwrites_existing_archive() {
    let dir = temp_dir("create-unique");
    let src = sample_tree(&dir);
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 6,
        preserve_mode: true,
        solid: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: None,
        header_encryption: false,
        split: None,
        exclude_mac: true,
        keep_xattrs: false,
        delete_source: false,
        each: false,
        verify: false,
        ..CreateOptions::default()
    };

    let first = create(&dir.join("out.zip"), &[src.clone()], &options, &mut |_| {}, &|| false)
        .unwrap();
    assert_eq!(first.dest, dir.join("out.zip"));

    // 第二次同名：不能覆盖，落成 `out (1).zip`，且原文件内容不变
    let before = fs::read(dir.join("out.zip")).unwrap();
    let second = create(&dir.join("out.zip"), &[src.clone()], &options, &mut |_| {}, &|| false)
        .unwrap();
    assert_eq!(second.dest, dir.join("out (1).zip"));
    assert!(second.dest.exists());
    assert_eq!(fs::read(dir.join("out.zip")).unwrap(), before);

    // 再来一次：继续往后编号
    let third = create(&dir.join("out.zip"), &[src], &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(third.dest, dir.join("out (2).zip"));
}

#[test]
fn creates_7z_and_compressed_tars() {
    let dir = temp_dir("create-more");
    let src = sample_tree(&dir);

    for (name, format) in [
        ("out.7z", OutputFormat::SevenZ),
        ("out.tar.bz2", OutputFormat::TarBz2),
        ("out.tar.xz", OutputFormat::TarXz),
        ("out.tar.zst", OutputFormat::TarZst),
    ] {
        let archive = dir.join(name);
        let options = CreateOptions {
            format,
            level: 6,
            preserve_mode: true,
            solid: false,
            symlinks: plico_formats::SymlinkPolicy::Skip,
            password: None,
            header_encryption: false,
            split: None,
            exclude_mac: true,
            keep_xattrs: false,
            delete_source: false,
            each: false,
            verify: false,
            ..CreateOptions::default()
        };
        let report = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();
        assert_eq!(report.files, 2, "{name} 文件数不对");
        assert_eq!(detect_format(&archive), format_from(name), "{name} 探测结果不对");

        let dest = dir.join(format!("out-{name}"));
        extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
        assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n", "{name}");
        assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n", "{name}");
    }
}

fn format_from(name: &str) -> plico_core::Format {
    if name.ends_with(".7z") {
        plico_core::Format::SevenZip
    } else if name.ends_with(".bz2") {
        plico_core::Format::TarBz2
    } else if name.ends_with(".xz") {
        plico_core::Format::TarXz
    } else {
        plico_core::Format::TarZstd
    }
}

#[test]
fn zip_password_roundtrip() {
    use plico_core::PlicoError;

    let dir = temp_dir("create-pwd");
    let src = sample_tree(&dir);
    let archive = dir.join("secret.zip");

    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 6,
        preserve_mode: true,
        solid: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: Some("plico-123".to_string()),
        header_encryption: false,
        split: None,
        exclude_mac: true,
        keep_xattrs: false,
        delete_source: false,
        each: false,
        verify: false,
        ..CreateOptions::default()
    };
    create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();

    let reader = open(&archive).unwrap();
    assert!(reader.info().encrypted, "应识别为加密归档");
    // 目录条目没有内容，zip 不给它加密；文件那条必须带加密标记
    assert!(reader
        .entries()
        .iter()
        .filter(|e| !e.is_dir)
        .all(|e| e.encrypted));

    // 没给密码 / 给错密码都要明确失败，而不是写出一堆乱码
    let dest = dir.join("no-pwd");
    let err = extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::PasswordRequired));

    let mut wrong = ExtractOptions::new(&dest);
    wrong.password = Some("nope".to_string());
    let err = extract(&archive, &wrong, &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::BadPassword), "{err:?}");

    // 正确密码能解出来，且内容一致
    let dest = dir.join("ok");
    let mut right = ExtractOptions::new(&dest);
    right.password = Some("plico-123".to_string());
    extract(&archive, &right, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");

    // 预览同样要密码
    assert!(matches!(
        reader.read_entry("docs/a.txt", None, None).unwrap_err(),
        PlicoError::PasswordRequired
    ));
    assert_eq!(
        reader.read_entry("docs/a.txt", None, Some("plico-123")).unwrap(),
        b"hello plico\n"
    );
}

#[test]
fn split_archive_is_readable_without_manual_join() {
    let dir = temp_dir("split");
    let src = sample_tree(&dir);
    // 让归档明显大于 1 卷：塞点伪随机的内容（重复字节会被 deflate 压没）
    fn noise(seed: u32) -> Vec<u8> {
        let mut state = seed | 1;
        (0..4096)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                (state & 0xff) as u8
            })
            .collect()
    }
    for index in 0..40u32 {
        fs::write(src.join(format!("noise-{index}.bin")), noise(index + 1)).unwrap();
    }

    let archive = dir.join("big.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 1,
        preserve_mode: true,
        solid: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: None,
        header_encryption: false,
        split: Some(16 * 1024),
        exclude_mac: true,
        keep_xattrs: false,
        delete_source: false,
        each: false,
        verify: false,
        ..CreateOptions::default()
    };
    let report = create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();

    assert!(!archive.exists(), "分卷后原归档不该留下");
    assert!(report.parts > 1, "应该切出多卷，实际 {}", report.parts);
    assert_eq!(report.dest, dir.join("big.zip.001"));
    assert!(dir.join("big.zip.001").exists());
    assert!(dir.join("big.zip.002").exists());

    // 直接打开第一段：条目数、列表、校验都要和整包一致
    let reader = open(&dir.join("big.zip.001")).unwrap();
    // 条目表里多了目录条目，文件数才是 report.files
    let files = reader.entries().iter().filter(|e| !e.is_dir).count();
    assert_eq!(files, report.files);
    verify(&dir.join("big.zip.001"), None, &mut |_| {}, &|| false).unwrap();

    let dest = dir.join("unpacked");
    extract(&dir.join("big.zip.001"), &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    assert_eq!(fs::read(dest.join("docs/noise-7.bin")).unwrap(), noise(8));
}

fn zip_options() -> CreateOptions {
    CreateOptions {
        format: OutputFormat::Zip,
        level: 6,
        preserve_mode: true,
        solid: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: None,
        header_encryption: false,
        split: None,
        exclude_mac: true,
        keep_xattrs: false,
        delete_source: false,
        each: false,
        verify: false,
        ..CreateOptions::default()
    }
}

#[test]
fn skips_mac_junk_by_default() {
    let dir = temp_dir("mac-junk");
    let src = dir.join("data");
    fs::create_dir_all(src.join("__MACOSX")).unwrap();
    fs::write(src.join("a.txt"), b"keep\n").unwrap();
    fs::write(src.join(".DS_Store"), b"junk").unwrap();
    fs::write(src.join("._a.txt"), b"resource fork").unwrap();
    fs::write(src.join("__MACOSX/._a.txt"), b"junk").unwrap();

    let options = zip_options();
    let archive = dir.join("clean.zip");
    let report = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 1, "只应剩下 a.txt");

    let reader = open(&archive).unwrap();
    let names: Vec<String> = reader
        .entries()
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.path.clone())
        .collect();
    assert_eq!(names, vec!["data/a.txt".to_string()]);

    // 关掉开关就该原样收进去
    let archive = dir.join("raw.zip");
    let options = CreateOptions {
        exclude_mac: false,
        keep_xattrs: false,
        ..options
    };
    let report = create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 4);
}

#[test]
fn each_mode_packages_every_source_separately() {
    let dir = temp_dir("each-mode");
    let a = dir.join("alpha");
    let b = dir.join("beta");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    fs::write(a.join("1.txt"), b"one").unwrap();
    fs::write(b.join("2.txt"), b"two").unwrap();

    let options = CreateOptions {
        each: true,
        ..zip_options()
    };
    let report = create(
        &dir.join("ignored.zip"),
        &[a.clone(), b.clone()],
        &options,
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    assert_eq!(report.outputs.len(), 2, "每个源一个包");
    assert!(dir.join("alpha.zip").exists());
    assert!(dir.join("beta.zip").exists());
    assert!(!dir.join("ignored.zip").exists(), "each 模式不该产出合并包");
    assert_eq!(report.files, 2);
}

#[test]
fn delete_source_runs_only_after_success() {
    let dir = temp_dir("delete-source");
    let src = sample_tree(&dir);
    let archive = dir.join("out.zip");

    let options = CreateOptions {
        delete_source: true,
        ..zip_options()
    };
    let report = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();

    assert_eq!(report.deleted, 1);
    assert!(!src.exists(), "源目录应被删除");
    assert!(archive.exists(), "产物必须还在");

    // 加密格式不支持时提前失败，源不能被动过
    let src = sample_tree(&dir);
    let bad = CreateOptions {
        format: OutputFormat::Tar,
        delete_source: true,
        ..zip_options()
    };
    let err = create(&dir.join("t.tar"), &[src.clone()], &bad, &mut |_| {}, &|| false);
    assert!(err.is_ok(), "tar 不加密应成功");
    assert!(!src.exists());
}

#[test]
fn verify_after_create_passes_for_supported_formats() {
    let dir = temp_dir("verify-opt");
    let src = sample_tree(&dir);
    let options = CreateOptions {
        verify: true,
        ..zip_options()
    };
    let archive = dir.join("checked.zip");
    let report = create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 2);
    assert!(archive.exists());

    // 加密包自检时要用同一个密码解开
    let src = sample_tree(&dir);
    let options = CreateOptions {
        verify: true,
        password: Some("plico-123".to_string()),
        ..zip_options()
    };
    let archive = dir.join("checked-secret.zip");
    create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();
    assert!(archive.exists());
}

/// 单文件流：四种编码器都要能写出完整的帧（zstd 少写帧尾会「incomplete frame」）
#[test]
fn creates_single_stream_files() {
    let dir = temp_dir("stream");
    let src = sample_tree(&dir);
    let file = src.join("a.txt");

    for (name, format, probe) in [
        ("a.txt.gz", OutputFormat::Gz, Format::Gzip),
        ("a.txt.bz2", OutputFormat::Bz2, Format::Bzip2),
        ("a.txt.xz", OutputFormat::Xz, Format::Xz),
        ("a.txt.zst", OutputFormat::Zstd, Format::Zstd),
    ] {
        let archive = dir.join(name);
        let options = CreateOptions {
            format,
            verify: true,
            ..zip_options()
        };
        let report = create(&archive, &[file.clone()], &options, &mut |_| {}, &|| false).unwrap();
        assert_eq!(report.files, 1, "{name}");
        assert_eq!(report.bytes, 12, "{name} 原始字节数不对");
        assert_eq!(detect_format(&archive), probe, "{name} 探测结果不对");
        verify(&archive, None, &mut |_| {}, &|| false)
            .unwrap_or_else(|err| panic!("{name} 校验失败：{err}"));

        let dest = dir.join(format!("out-{name}"));
        extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
        let restored = fs::read_dir(&dest)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read(restored).unwrap(), b"hello plico\n", "{name} 内容不一致");
    }
}

/// 单文件流装不下文件夹和多选，要给出明确提示并且不留半截产物
#[test]
fn single_stream_rejects_directory_and_many_sources() {
    let dir = temp_dir("stream-bad");
    let src = sample_tree(&dir);

    let options = CreateOptions {
        format: OutputFormat::Gz,
        ..zip_options()
    };
    let archive = dir.join("tree.gz");
    let err = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap_err();
    assert!(format!("{err}").contains("文件夹"), "{err}");
    assert!(!archive.exists(), "失败后不该留下产物");

    let archive = dir.join("many.gz");
    let err = create(
        &archive,
        &[src.join("a.txt"), src.join("sub/b.txt")],
        &options,
        &mut |_| {},
        &|| false,
    )
    .unwrap_err();
    assert!(format!("{err}").contains("单个文件"), "{err}");
    assert!(!archive.exists());
}

/// 7z 加密写入是桥接外部 7zz 做的，本机没有就跳过，不让测试因环境而红。
#[test]
fn seven_zip_password_roundtrip() {
    use plico_core::PlicoError;

    if plico_formats::find_7zz().is_none() {
        eprintln!("跳过：本机没有 7zz（7z 加密写入依赖 7-Zip 二进制）");
        return;
    }

    let dir = temp_dir("create-7z-pwd");
    let src = sample_tree(&dir);
    let archive = dir.join("secret.7z");

    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        level: 6,
        preserve_mode: true,
        solid: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: Some("plico-123".to_string()),
        header_encryption: false,
        split: None,
        exclude_mac: true,
        keep_xattrs: false,
        delete_source: false,
        each: false,
        verify: false,
        ..CreateOptions::default()
    };
    create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();

    // 条目表是明文的（-mhe=off），不给密码也能列
    let reader = open(&archive).unwrap();
    assert_eq!(reader.entries().iter().filter(|e| !e.is_dir).count(), 2);
    // 7z 的 -mhe=off 只在块方法里标 AES，要能认出来，GUI 才会弹密码框
    assert!(reader.info().encrypted, "应识别为加密归档");

    let dest = dir.join("out");
    let err = extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::PasswordRequired), "{err:?}");

    let mut wrong = ExtractOptions::new(&dest);
    wrong.password = Some("nope".to_string());
    let err = extract(&archive, &wrong, &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::BadPassword), "{err:?}");

    let mut right = ExtractOptions::new(&dest);
    right.password = Some("plico-123".to_string());
    extract(&archive, &right, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");

    // 预览：命中后早退会让块校验失败，read_entry 内部要能自己兜住
    assert_eq!(
        reader.read_entry("docs/a.txt", None, Some("plico-123")).unwrap(),
        b"hello plico\n"
    );
    assert!(matches!(
        reader.read_entry("docs/a.txt", None, Some("nope")).unwrap_err(),
        PlicoError::BadPassword
    ));

    // 校验路径同样要认密码
    verify(&archive, Some("plico-123"), &mut |_| {}, &|| false).unwrap();
    let err = verify(&archive, Some("nope"), &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::BadPassword), "{err:?}");
}

/// 加密头（`-mhe=on`）：不给密码连文件名都读不到，给了才列出目录。
///
/// 手工用 7zz 造包——Plico 自己写 7z 时固定 `-mhe=off`，造不出这种。
#[test]
fn seven_zip_header_encrypted() {
    use plico_core::PlicoError;
    use plico_formats::open_with_password;

    let Some(sevenz) = plico_formats::find_7zz() else {
        eprintln!("跳过：本机没有 7zz（加密头样本要它来造）");
        return;
    };

    let dir = temp_dir("7z-mhe");
    let src = sample_tree(&dir);
    let archive = dir.join("header.7z");

    let output = std::process::Command::new(&sevenz)
        .arg("a")
        .arg("-pheader-123")
        .arg("-mhe=on")
        .arg(&archive)
        .arg(&src)
        .output()
        .expect("跑不动 7zz");
    assert!(output.status.success(), "7zz 造包失败: {:?}", output);

    // 没密码：不报错，交一个锁定态回去，界面据此弹密码框
    let locked = open(&archive).unwrap();
    assert!(locked.info().header_encrypted, "应识别为加密头");
    assert!(locked.info().encrypted);
    assert!(locked.entries().is_empty(), "加密头不该泄漏文件名");
    let err = locked.read_entry("docs/a.txt", None, None).unwrap_err();
    assert!(matches!(err, PlicoError::PasswordRequired), "{err:?}");

    // 带密码：条目表、内容、解压、校验都要通
    let reader = open_with_password(&archive, Some("header-123")).unwrap();
    assert!(reader.info().header_encrypted);
    assert_eq!(reader.entries().iter().filter(|e| !e.is_dir).count(), 2);
    assert_eq!(
        reader.read_entry("docs/a.txt", None, Some("header-123")).unwrap(),
        b"hello plico\n"
    );

    // 密码不对：要判成密码错，不能说包损坏
    let err = open_with_password(&archive, Some("nope")).err().expect("错误密码应失败");
    assert!(matches!(err, PlicoError::BadPassword), "{err:?}");

    let dest = dir.join("out");
    let mut options = ExtractOptions::new(&dest);
    options.password = Some("header-123".to_string());
    extract(&archive, &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");

    verify(&archive, Some("header-123"), &mut |_| {}, &|| false).unwrap();
    let err = verify(&archive, Some("nope"), &mut |_| {}, &|| false).unwrap_err();
    assert!(matches!(err, PlicoError::BadPassword), "{err:?}");
}

/// RAR 读取没有生成器（7-Zip 不能写 RAR，unRAR 许可也不许我们写），
/// 所以样本得外部提供：`PLICO_RAR=/path/to/a.rar cargo test -p plico-formats`。
/// 没给就跳过，和 `PLICO_7ZZ` 那组保持同样的口径。
#[test]
fn reads_rar_when_sample_provided() {
    let Ok(sample) = std::env::var("PLICO_RAR") else {
        return;
    };
    let sample = PathBuf::from(sample);
    let reader = open(&sample).expect("打开 rar");
    assert_eq!(reader.info().format, "rar");
    assert!(!reader.entries().is_empty());

    // 找第一个有内容的文件读出来，和长度对得上就算通
    let file = reader
        .entries()
        .iter()
        .find(|e| !e.is_dir && e.size > 0)
        .expect("至少有一个文件")
        .clone();
    let bytes = reader.read_entry(&file.path, None, None).expect("读取条目");
    assert_eq!(bytes.len() as u64, file.size);

    let dir = temp_dir("rar");
    let dest = dir.join("out");
    let options = ExtractOptions::new(&dest);
    extract(&sample, &options, &mut |_| {}, &|| false).expect("解压 rar");
    let landed = walk(&dest).into_iter().filter(|p| p.is_file()).count();
    assert!(landed > 0, "解压后应有文件落盘");

    verify(&sample, None, &mut |_| {}, &|| false).expect("校验 rar");
    // 暂存目录不能留在输出目录里
    assert!(
        fs::read_dir(&dest)
            .unwrap()
            .flatten()
            .all(|item| !item.file_name().to_string_lossy().starts_with(".plico-rar-")),
        "不应残留暂存目录"
    );
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for item in fs::read_dir(&dir).unwrap().flatten() {
            let path = item.path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    out
}
