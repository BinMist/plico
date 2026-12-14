//! 属性面板的技术细节：字典大小、最大块、CRC 覆盖。
//!
//! 这组断言要真的起一次 `7zz`：没有 7zz 的机器上直接跳过，别把「没装工具」
//! 当成「解析错了」。

use std::fs;
use std::path::{Path, PathBuf};

use plico_formats::technical::probe;
use plico_formats::{create, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-tech-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn seven_zip_ready() -> bool {
    plico_formats::find_7zz().is_some()
}

/// 造一个两文件的 7z：一块 300KB、一块 50KB（不固实 → 每文件一块）
fn build(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.bin"), vec![7u8; 300 * 1024]).unwrap();
    fs::write(src.join("b.bin"), vec![3u8; 50 * 1024]).unwrap();
    let archive = dir.join("s.7z");
    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        level: 1,
        solid: false,
        ..CreateOptions::default()
    };
    create(&archive, &[src], &options, &mut |_| {}, &|| false).unwrap();
    archive
}

#[test]
fn block_size_and_crc_coverage_come_from_7zz() {
    if !seven_zip_ready() {
        eprintln!("跳过：这台机器没有 7zz");
        return;
    }
    let dir = temp_dir("7z");
    let archive = build(&dir);
    let technical = probe(&archive, None);

    assert_eq!(technical.method.as_deref(), Some("LZMA2:18"));
    assert_eq!(technical.dictionary, Some(256 * 1024));
    // 非固实：每个文件一块，最大一块就是 300KB
    assert_eq!(technical.block_size, Some(300 * 1024));
    assert_eq!(technical.entries, 2);
    assert_eq!(technical.crc_entries, 2);
    assert!(technical.first_crc.is_some());
}