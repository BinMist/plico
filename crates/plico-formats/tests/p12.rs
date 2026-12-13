//! P12 覆盖：解压后的元数据保真。
//!
//! 三件事在这里钉住——条目时间戳要原样落到磁盘、zip 的权限位别丢、
//! 目录的时间戳得等子树写完再回填（否则永远是「刚刚」）。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::{apply_metadata, ExtractOptions};
use plico_formats::{create, extract, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p12-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// 2001-09-09 01:46:40 UTC，跟「现在」差得足够远，不会撞上默认值。
const OLD: i64 = 1_000_000_000;

fn mtime_of(path: &Path) -> i64 {
    fs::metadata(path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn sample(root: &Path) -> PathBuf {
    let src = root.join("src");
    fs::create_dir_all(src.join("子目录")).unwrap();
    let script = src.join("run.sh");
    fs::write(&script, b"#!/bin/sh\necho hi\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(src.join("子目录/note.txt"), b"note\n").unwrap();
    fs::create_dir_all(src.join("空目录")).unwrap();
    apply_metadata(&script, Some(0o755), Some(OLD));
    apply_metadata(&src.join("子目录/note.txt"), Some(0o644), Some(OLD));
    // 目录的时间放在文件写完之后设，否则会被创建子项这个动作刷掉
    apply_metadata(&src.join("子目录"), Some(0o755), Some(OLD));
    apply_metadata(&src.join("空目录"), Some(0o755), Some(OLD));
    apply_metadata(&src, Some(0o755), Some(OLD));
    src
}

fn extract_into(archive: &Path, out: &Path) {
    fs::create_dir_all(out).unwrap();
    extract(
        archive,
        &ExtractOptions::new(out),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
}

#[test]
fn zip_keeps_mtime_and_mode() {
    let dir = temp_dir("zip");
    let src = sample(&dir);
    let archive = dir.join("a.zip");
    create(
        &archive,
        &[src],
        &CreateOptions {
            format: OutputFormat::Zip,
            ..CreateOptions::default()
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    let out = dir.join("out");
    extract_into(&archive, &out);

    let script = out.join("src/run.sh");
    let note = out.join("src/子目录/note.txt");
    assert_eq!(mtime_of(&script), OLD, "zip 解压丢了修改时间");
    assert!(out.join("src/空目录").is_dir(), "zip 丢了空目录");
    assert_eq!(mtime_of(&note), OLD, "zip 解压丢了修改时间");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&script).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755, "zip 解压丢了执行位");
    }
}

#[test]
fn tar_keeps_mtime() {
    let dir = temp_dir("tar");
    let src = sample(&dir);
    let archive = dir.join("a.tar");
    create(
        &archive,
        &[src],
        &CreateOptions {
            format: OutputFormat::Tar,
            ..CreateOptions::default()
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    let out = dir.join("out");
    extract_into(&archive, &out);
    assert_eq!(mtime_of(&out.join("src/run.sh")), OLD, "tar 解压丢了修改时间");
    assert!(out.join("src/空目录").is_dir(), "tar 丢了空目录");
}

#[test]
fn sevenz_keeps_mtime() {
    if plico_formats::find_7zz().is_none() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("7z");
    let src = sample(&dir);
    let archive = dir.join("a.7z");
    create(
        &archive,
        &[src],
        &CreateOptions {
            format: OutputFormat::SevenZ,
            ..CreateOptions::default()
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    let out = dir.join("out");
    extract_into(&archive, &out);
    assert_eq!(mtime_of(&out.join("src/run.sh")), OLD, "7z 解压丢了修改时间");
    assert!(out.join("src/空目录").is_dir(), "7z 丢了空目录");
}

#[test]
fn directory_stamp_applies_after_children() {
    let dir = temp_dir("dir");
    let src = sample(&dir);
    // 用系统 tar 打包：它会把目录本身也写成条目，正好覆盖「目录时间要最后回填」
    let archive = dir.join("a.tar");
    let status = std::process::Command::new("/usr/bin/tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(&dir)
        .arg("src")
        .status()
        .unwrap();
    assert!(status.success());

    let out = dir.join("out");
    extract_into(&archive, &out);
    // 目录的时间要在所有子文件写完之后回填，否则会被子文件的写入刷成「现在」
    let stamp = mtime_of(&out.join("src/子目录"));
    assert!(
        (stamp - OLD).abs() <= 2,
        "目录时间没回填，还是写文件时的时间：{stamp}"
    );
}

#[test]
fn gzip_keeps_mtime() {
    let dir = temp_dir("gz");
    let src = dir.join("notes.txt");
    fs::write(&src, b"hello\n").unwrap();
    apply_metadata(&src, Some(0o644), Some(OLD));

    let archive = dir.join("notes.txt.gz");
    create(
        &archive,
        &[src],
        &CreateOptions {
            format: OutputFormat::Gz,
            ..CreateOptions::default()
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    let out = dir.join("out");
    extract_into(&archive, &out);
    assert_eq!(mtime_of(&out.join("notes.txt")), OLD, "gz 解压丢了修改时间");
}

#[test]
fn empty_directory_survives_roundtrip() {
    let dir = temp_dir("empty");
    let src = dir.join("src");
    fs::create_dir_all(src.join("空目录/更空")).unwrap();
    fs::write(src.join("a.txt"), b"a\n").unwrap();

    for (format, name) in [(OutputFormat::Zip, "a.zip"), (OutputFormat::Tar, "a.tar")] {
        let archive = dir.join(name);
        create(
            &archive,
            &[src.clone()],
            &CreateOptions {
                format,
                ..CreateOptions::default()
            },
            &mut |_| {},
            &|| false,
        )
        .unwrap();

        let out = dir.join(format!("out-{}", format!("{format:?}")));
        extract_into(&archive, &out);
        assert!(
            out.join("src/空目录/更空").is_dir(),
            "{name} 丢掉了空目录"
        );
    }
}
#[test]
fn colliding_root_dir_renames_as_a_whole() {
    let dir = temp_dir("root");
    let src = sample(&dir);
    let archive = dir.join("a.zip");
    create(
        &archive,
        &[src],
        &CreateOptions {
            format: OutputFormat::Zip,
            ..CreateOptions::default()
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();

    // 解到源所在目录：里面已经有同名 src，整包应整体落到 `src (1)`
    extract_into(&archive, &dir);
    let moved = dir.join("src (1)");
    assert!(moved.is_dir(), "根目录没整体改名");
    assert!(moved.join("run.sh").is_file(), "文件没跟着进改名后的目录");
    assert!(moved.join("子目录/note.txt").is_file());
    assert!(moved.join("空目录").is_dir());
    // 原来的 src 不能被写脏
    assert!(!dir.join("src/run (1).sh").exists(), "文件散落在原目录里了");
}
