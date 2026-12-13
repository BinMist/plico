//! P11 覆盖：7z 头部加密（`-mhe=on`）写入后能被自己读回。
//!
//! 这条以前是刻意关掉的：担心写出来的包自己打不开。实际写一次、读一次，
//! 用同一个密码走 `open_with_password`，条目表和解压结果都要对得上。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::ExtractOptions;
use plico_formats::{create, extract, open, open_with_password, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p11-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_tree(root: &Path) -> PathBuf {
    let src = root.join("文档");
    fs::create_dir_all(src.join("子目录")).unwrap();
    fs::write(src.join("a.txt"), b"hello plico\n").unwrap();
    fs::write(src.join("子目录/b.txt"), b"second file\n").unwrap();
    src
}

#[test]
fn header_encrypted_7z_roundtrip() {
    if plico_formats::find_7zz().is_none() {
        eprintln!("跳过：本机没有 7zz（加密 7z 写入依赖 7-Zip 二进制）");
        return;
    }

    let dir = temp_dir("mhe");
    let src = sample_tree(&dir);
    let archive = dir.join("hdr.7z");

    let mut opts = CreateOptions {
        format: OutputFormat::SevenZ,
        ..CreateOptions::default()
    };
    opts.password = Some("plico-123".to_string());
    opts.header_encryption = true;
    create(&archive, &[src], &opts, &mut |_| {}, &|| false).unwrap();

    // 没有密码：连条目名都不该看到
    let locked = open(&archive).unwrap();
    assert!(locked.entries().is_empty(), "加密头不该泄露条目名");
    assert!(locked.info().header_encrypted);

    // 有密码：条目、路径都在
    let reader = open_with_password(&archive, Some("plico-123")).unwrap();
    let paths: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(
        paths.iter().any(|p| p.ends_with("a.txt")),
        "读不到条目名：{paths:?}"
    );

    let out = dir.join("out");
    fs::create_dir_all(&out).unwrap();
    let mut options = ExtractOptions::new(&out);
    options.password = Some("plico-123".to_string());
    extract(&archive, &options, &mut |_| {}, &|| false).unwrap();

    let mut found = Vec::new();
    for entry in walk(&out) {
        if entry.ends_with("a.txt") || entry.ends_with("b.txt") {
            found.push(entry);
        }
    }
    assert_eq!(found.len(), 2, "解压结果不完整：{found:?}");
    assert!(found.iter().any(|p| p.ends_with("b.txt")), "{found:?}");

    // 错密码必须报错，不能悄悄产出空目录
    let bad = dir.join("bad");
    fs::create_dir_all(&bad).unwrap();
    let mut wrong = ExtractOptions::new(&bad);
    wrong.password = Some("nope".to_string());
    assert!(extract(&archive, &wrong, &mut |_| {}, &|| false).is_err());
}

fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(read) = fs::read_dir(root) else {
        return out;
    };
    for item in read.flatten() {
        let path = item.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path.to_string_lossy().to_string());
        }
    }
    out
}