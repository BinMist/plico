//! 7z 写入的清单模式：符号链接环、emoji 文件名、排除规则。
//!
//! 这三样曾经让「让 7zz 自己递归」的实现直接整体失败：环会打出 errno 62，
//! emoji 会被 7zz 的清单解码判成非法条目。这里固化住修复后的行为。

use std::fs;
use std::path::{Path, PathBuf};

use plico_formats::{create, open, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-7zlist-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn seven_zip_ready() -> bool {
    plico_formats::find_7zz().is_some()
}

fn options(exclude: Vec<String>) -> CreateOptions {
    CreateOptions {
        format: OutputFormat::SevenZ,
        level: 1,
        exclude,
        ..CreateOptions::default()
    }
}

#[cfg(unix)]
fn plant_loop(src: &Path) {
    std::os::unix::fs::symlink("../sub", src.join("sub")).unwrap_or_else(|_| {
        // 目录还不存在时先建好再摆链接
        fs::create_dir_all(src.join("sub")).unwrap();
        std::os::unix::fs::symlink("../sub", src.join("sub")).ok().unwrap();
    });
}

/// 环 + emoji + 空格 + 中文名：整包仍要建成功，条目数要对得上。
#[cfg(unix)]
#[test]
fn writes_archive_with_symlink_loop_and_emoji() {
    if !seven_zip_ready() {
        eprintln!("跳过：没有 7zz");
        return;
    }
    let dir = temp_dir("loop");
    let src = dir.join("src");
    fs::create_dir_all(src.join("sub/deep")).unwrap();
    fs::write(src.join("sub/deep/leaf.txt"), b"leaf\n").unwrap();
    fs::write(src.join("中文 名字.txt"), b"cn\n").unwrap();
    fs::write(src.join("\u{1F680} emoji.txt"), b"rocket\n").unwrap();
    std::os::unix::fs::symlink("../sub", src.join("loop")).unwrap();

    let archive = dir.join("out.7z");
    create(&archive, std::slice::from_ref(&src), &options(vec![]), &mut |_| {}, &|| false)
        .expect("含符号链接环的目录也要能建包");

    let reader = open(&archive).expect("产物应可读取");
    let paths: Vec<String> = reader
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert!(
        paths.iter().any(|path| path.ends_with("leaf.txt")),
        "叶子文件应进包：{paths:?}"
    );
    assert!(
        paths.iter().any(|path| path.contains("emoji")),
        "emoji 文件名应进包：{paths:?}"
    );
    // 符号链接本身不跟、也不进包：环不该在包里出现第二层
    assert!(
        !paths.iter().any(|path| path.contains("loop/")),
        "符号链接不该被跟随：{paths:?}"
    );
}

/// 清单模式下排除规则仍然生效（7zz 不再自己递归，全靠候选清单剪枝）。
#[test]
fn listfile_respects_exclude() {
    if !seven_zip_ready() {
        eprintln!("跳过：没有 7zz");
        return;
    }
    let dir = temp_dir("exclude");
    let src = dir.join("src");
    fs::create_dir_all(src.join("logs")).unwrap();
    fs::write(src.join("keep.txt"), b"keep\n").unwrap();
    fs::write(src.join("logs/a.log"), b"log\n").unwrap();
    fs::write(src.join("b.log"), b"log\n").unwrap();

    let archive = dir.join("out.7z");
    create(
        &archive,
        std::slice::from_ref(&src),
        &options(vec!["*.log".to_string()]),
        &mut |_| {},
        &|| false,
    )
    .expect("建包应成功");

    let reader = open(&archive).expect("产物应可读取");
    let paths: Vec<String> = reader
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert_eq!(paths.len(), 1, "只剩 keep.txt：{paths:?}");
    assert!(paths[0].ends_with("keep.txt"));
}