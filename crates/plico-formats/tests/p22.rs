//! P22：属性面板的「技术细节」探测。
//!
//! 探测走 `7zz l -slt`，所以这些用例在没装 7-Zip 组件的机器上会跳过。

use std::fs;
use std::path::PathBuf;

use plico_formats::technical::probe;
use plico_formats::{create, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p22-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn have_7zz() -> bool {
    plico_formats::find_7zz().is_some()
}

fn seed(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(dir.join("docs/a.txt"), b"hello plico".repeat(200)).unwrap();
    fs::write(dir.join("docs/b.txt"), b"second file").unwrap();
}

#[test]
fn zip_reports_method_and_single_volume() {
    if !have_7zz() {
        eprintln!("跳过：没有 7zz");
        return;
    }
    let dir = temp_dir("zip");
    seed(&dir);
    let archive = dir.join("x.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 5,
        exclude_mac: false,
        ..CreateOptions::default()
    };
    create(&archive, &[dir.join("docs")], &options, &mut |_| {}, &|| false).unwrap();

    let technical = probe(&archive, None);
    assert_eq!(technical.volumes, 1, "单包应该是 1 卷");
    assert!(technical.disk_bytes > 0);
    let method = technical
        .entry_method
        .or(technical.method)
        .unwrap_or_default()
        .to_lowercase();
    assert!(method.contains("deflate") || method.contains("store"), "方法：{method}");
    assert!(technical.first_crc.is_some(), "zip 条目应该带 CRC");
}

#[test]
fn seven_z_reports_solid_and_blocks() {
    if !have_7zz() {
        eprintln!("跳过：没有 7zz");
        return;
    }
    let dir = temp_dir("7z");
    seed(&dir);
    let archive = dir.join("x.7z");
    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        level: 5,
        exclude_mac: false,
        ..CreateOptions::default()
    };
    create(&archive, &[dir.join("docs")], &options, &mut |_| {}, &|| false).unwrap();

    let technical = probe(&archive, None);
    assert!(technical.method.is_some(), "7z 应该有压缩方法");
    assert!(technical.blocks.unwrap_or(0) >= 1, "块数：{:?}", technical.blocks);
    assert!(technical.solid.is_some(), "7z 应该能判固实");
}

#[test]
fn split_archive_counts_all_volumes() {
    if !have_7zz() {
        eprintln!("跳过：没有 7zz");
        return;
    }
    let dir = temp_dir("split");
    seed(&dir);
    // 4 MB 不可压内容，保证切成多卷
    let bulk: Vec<u8> = (0..4 * 1024 * 1024u32).map(|i| i.wrapping_mul(2654435761) as u8).collect();
    fs::write(dir.join("docs/bulk.bin"), &bulk).unwrap();

    let archive = dir.join("s.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 0,
        split: Some(1024 * 1024),
        exclude_mac: false,
        ..CreateOptions::default()
    };
    create(&archive, &[dir.join("docs")], &options, &mut |_| {}, &|| false).unwrap();

    // 从第一段出发能数全；从中间一段也要能数全（`count_volumes` 按基名数）
    let first = probe(&dir.join("s.zip.001"), None);
    assert!(first.volumes >= 2, "分卷数：{}", first.volumes);
    let middle = probe(&dir.join("s.zip.002"), None);
    assert_eq!(middle.volumes, first.volumes, "从中间一段也要数出同样的卷数");
}