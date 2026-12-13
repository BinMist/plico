//! RAR 写入的回归测试。
//!
//! RAR 写不进来（专有格式），只能调 RARLAB 的 `rar` 命令行。测试机上没有
//! `rar` 时这些用例直接跳过：设 `PLICO_RAR_CLI=/path/to/rar` 才跑，否则 `cargo test`
//! 在裸机上也能全绿。

use std::fs;
use std::path::{Path, PathBuf};

use plico_formats::rar_cli::find_rar;
use plico_formats::{create, open_with_password, CreateOptions, OutputFormat};

fn have_rar() -> bool {
    find_rar().is_some()
}

/// 每个用例一个独立目录，结束不清理——临时目录名带用例名，排查时好认。
fn case_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-rar-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(dir.join("docs/a.txt"), b"hello rar").unwrap();
    fs::create_dir_all(dir.join("docs/emptydir")).unwrap();
    dir
}

fn options(format: OutputFormat) -> CreateOptions {
    CreateOptions {
        format,
        level: 5,
        preserve_mode: true,
        password: None,
        split: None,
        exclude_mac: true,
        delete_source: false,
        each: false,
        verify: false,
        solid: false,
        header_encryption: false,
        ..CreateOptions::default()
    }
}

fn noop(_: plico_core::Progress) {}

fn run(dir: &Path, archive: &Path, options: &CreateOptions) -> plico_formats::CreateReport {
    create(archive, &[dir.join("docs")], options, &mut noop, &|| false).unwrap()
}

#[test]
fn writes_plain_rar() {
    if !have_rar() {
        eprintln!("跳过：没找到 rar 命令行（PLICO_RAR_CLI）");
        return;
    }
    let dir = case_dir("plain");
    let archive = dir.join("out.rar");
    let report = run(&dir, &archive, &options(OutputFormat::Rar));

    assert!(archive.exists(), "主包应该落在 out.rar");
    assert_eq!(report.files, 1);
    assert_eq!(report.bytes, 9);
    assert_eq!(report.parts, 0);

    // 自己写的包自己要读得回来，且空目录也在
    let reader = open_with_password(&archive, None).unwrap();
    let paths: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(paths.contains(&"docs/a.txt".to_string()), "条目：{paths:?}");
    assert!(paths.contains(&"docs/emptydir".to_string()));
}

#[test]
fn password_and_header_encryption() {
    if !have_rar() {
        eprintln!("跳过：没找到 rar 命令行（PLICO_RAR_CLI）");
        return;
    }
    let dir = case_dir("secret");
    let archive = dir.join("enc.rar");
    let mut opts = options(OutputFormat::Rar);
    opts.password = Some("abc123".to_string());
    opts.header_encryption = true;
    run(&dir, &archive, &opts);

    // 头加密：不给密码连条目表都读不出来
    let locked = open_with_password(&archive, None).unwrap();
    assert!(locked.entries().is_empty());
    assert!(locked.info().header_encrypted);

    let opened = open_with_password(&archive, Some("abc123")).unwrap();
    assert_eq!(opened.entries().len(), 2);

    let wrong = open_with_password(&archive, Some("nope"));
    assert!(wrong.is_err(), "错密码应该报错");
}

#[test]
fn split_uses_part_naming_and_reads_back() {
    if !have_rar() {
        eprintln!("跳过：没找到 rar 命令行（PLICO_RAR_CLI）");
        return;
    }
    let dir = case_dir("split");
    // 4 MB 随机内容，压不动，保证真的切成多卷
    let bulk = dir.join("docs/bulk.bin");
    let mut bytes = Vec::with_capacity(4 * 1024 * 1024);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    for _ in 0..(4 * 1024 * 1024) {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        bytes.push((seed >> 33) as u8);
    }
    fs::write(&bulk, &bytes).unwrap();

    let archive = dir.join("sp.rar");
    let mut opts = options(OutputFormat::Rar);
    opts.level = 0; // 只存储，保证体积不缩水
    opts.split = Some(1024 * 1024);
    let report = run(&dir, &archive, &opts);

    assert!(report.parts >= 2, "应该切成多卷，实际 {}", report.parts);
    assert!(dir.join("sp.part1.rar").exists(), "分卷名应是 .part1.rar");
    assert!(!archive.exists() || report.parts > 0);

    // 从首卷读回：7zz 自己会顺着往下找
    let reader = open_with_password(&dir.join("sp.part1.rar"), None).unwrap();
    let total: u64 = reader.entries().iter().map(|e| e.size).sum();
    assert!(total >= 4 * 1024 * 1024, "合计大小 {total}");
}

#[test]
fn missing_rar_cli_gives_actionable_error() {
    // 明确把可执行文件指到不存在的位置，验证文案而不是「找不到格式」
    std::env::set_var("PLICO_RAR_CLI", "/nonexistent/rar");
    let dir = case_dir("missing");
    let archive = dir.join("x.rar");
    let err = create(
        &archive,
        &[dir.join("docs")],
        &options(OutputFormat::Rar),
        &mut noop,
        &|| false,
    )
    .unwrap_err();
    let text = format!("{err}");
    assert!(text.contains("rar"), "错误里要说清装什么：{text}");
    assert!(text.contains("brew") || text.contains("rarlab"), "{text}");
    std::env::remove_var("PLICO_RAR_CLI");
}