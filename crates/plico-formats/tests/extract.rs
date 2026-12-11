use std::fs;
use std::path::{Path, PathBuf};

use plico_core::{ConflictPolicy, ExtractOptions, PlicoError};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-extract-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn no_progress(_: plico_core::Progress) {}
fn never_cancel() -> bool {
    false
}

fn extract(path: &Path, dest: &Path, conflict: ConflictPolicy) -> plico_core::ExtractReport {
    let mut options = ExtractOptions::new(dest);
    options.conflict = conflict;
    plico_formats::extract(path, &options, &mut no_progress, &never_cancel).unwrap()
}

#[test]
fn extracts_zip_with_structure() {
    let dest = temp_dir("zip");
    let report = extract(&fixture("sample.zip"), &dest, ConflictPolicy::Rename);

    assert_eq!(report.files, 4, "readme + notes + 中文说明 + IMG");
    assert_eq!(
        fs::read_to_string(dest.join("readme.txt")).unwrap().trim(),
        "Plico 归档引擎测试样本"
    );
    assert!(dest.join("docs/中文说明.txt").exists());
    assert!(dest.join("photos/2024/IMG_😀.jpg").exists());
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn extracts_tar_gz() {
    let dest = temp_dir("targz");
    let report = extract(&fixture("sample.tar.gz"), &dest, ConflictPolicy::Rename);
    assert!(report.files >= 4);
    assert!(dest.join("readme.txt").exists());
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn traversal_entries_never_escape_dest() {
    let dest = temp_dir("safe");
    let report = extract(&fixture("traversal.zip"), &dest, ConflictPolicy::Overwrite);

    assert_eq!(report.files, 0);
    assert_eq!(report.unsafe_entries, 2);
    // 目标目录之外不能出现任何被写出的文件
    assert!(!dest.join("../../escape.txt").exists());
    assert!(!Path::new("/etc/passwd.plico").exists());

    let written: Vec<_> = walk(&dest);
    assert!(written.is_empty(), "不应写出任何文件：{:?}", written);
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn rename_policy_keeps_existing_file() {
    let dest = temp_dir("conflict");
    fs::write(dest.join("readme.txt"), b"user data").unwrap();

    let report = extract(&fixture("sample.zip"), &dest, ConflictPolicy::Rename);
    assert_eq!(report.files, 4);
    assert_eq!(fs::read(dest.join("readme.txt")).unwrap(), b"user data");
    assert!(dest.join("readme (1).txt").exists());
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn skip_policy_leaves_existing_file() {
    let dest = temp_dir("skip");
    fs::write(dest.join("readme.txt"), b"user data").unwrap();

    let report = extract(&fixture("sample.zip"), &dest, ConflictPolicy::Skip);
    assert_eq!(report.skipped, 1);
    assert_eq!(fs::read(dest.join("readme.txt")).unwrap(), b"user data");
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn overwrite_policy_replaces_file() {
    let dest = temp_dir("overwrite");
    fs::write(dest.join("readme.txt"), b"old").unwrap();

    extract(&fixture("sample.zip"), &dest, ConflictPolicy::Overwrite);
    assert_ne!(fs::read(dest.join("readme.txt")).unwrap(), b"old");
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn cancel_leaves_no_partial_files() {
    let dest = temp_dir("cancel");
    let options = ExtractOptions::new(&dest);
    let result = plico_formats::extract(
        &fixture("sample.zip"),
        &options,
        &mut no_progress,
        &|| true, // 立刻取消
    );
    assert!(matches!(result, Err(PlicoError::Cancelled)));
    assert!(walk(&dest).is_empty());
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn progress_is_monotonic() {
    let dest = temp_dir("progress");
    let options = ExtractOptions::new(&dest);
    let mut samples: Vec<u64> = Vec::new();
    let report = plico_formats::extract(
        &fixture("sample.zip"),
        &options,
        &mut |p| samples.push(p.bytes_done),
        &never_cancel,
    )
    .unwrap();

    assert!(!samples.is_empty());
    assert!(samples.windows(2).all(|w| w[0] <= w[1]), "进度必须单调不减");
    assert_eq!(*samples.last().unwrap(), report.bytes);
    let _ = fs::remove_dir_all(&dest);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else {
                out.push(path);
            }
        }
    }
    out
}
#[test]
fn only_matches_files_and_folders() {
    let dest = temp_dir("only-dir");
    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Rename;
    // 选中目录：整棵子树都要出来，别处的一律不碰
    options.only = Some(vec!["docs".to_string()]);
    let report = plico_formats::extract(&fixture("sample.zip"), &options, &mut no_progress, &never_cancel)
        .unwrap();

    assert_eq!(report.files, 2, "docs 下只有两个文件");
    assert!(dest.join("docs/中文说明.txt").exists());
    assert!(dest.join("docs/notes.md").exists());
    assert!(!dest.join("readme.txt").exists(), "没选中的条目不能落盘");
    assert!(!dest.join("photos").exists());

    // 精确到文件时不该把同名前缀的兄弟带出来
    let dest = temp_dir("only-file");
    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Rename;
    options.only = Some(vec!["readme.txt".to_string()]);
    let report = plico_formats::extract(&fixture("sample.zip"), &options, &mut no_progress, &never_cancel)
        .unwrap();

    assert_eq!(report.files, 1);
    assert!(dest.join("readme.txt").exists());
    assert!(!dest.join("docs").exists());
}
