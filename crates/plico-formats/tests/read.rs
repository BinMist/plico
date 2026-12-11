use std::path::PathBuf;

use plico_core::{detect, sanitize_entry_path, Format};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[test]
fn detects_three_fixtures() {
    assert_eq!(detect(&fixture("sample.zip")), Format::Zip);
    assert_eq!(detect(&fixture("sample.tar")), Format::Tar);
    // 复合格式必须先解出 tar 头再判定，不能只看 gzip 魔数
    assert_eq!(detect(&fixture("sample.tar.gz")), Format::TarGz);
}

#[test]
fn zip_lists_and_reads_utf8_names() {
    let reader = plico_formats::open(&fixture("sample.zip")).unwrap();
    assert_eq!(reader.info().format, "zip");

    let readme = reader
        .entries()
        .iter()
        .find(|e| e.path == "readme.txt")
        .expect("readme.txt 应在列表中");
    assert_eq!(readme.size, 31);
    assert!(!readme.is_dir);

    let bytes = reader.read_entry("readme.txt", None, None).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("Plico"));

    let zh = reader
        .entries()
        .iter()
        .find(|e| e.path == "docs/中文说明.txt")
        .expect("中文文件名应被正确解码");
    assert_eq!(zh.size, 13);
}

#[test]
fn zip_directory_entries_have_no_trailing_slash() {
    let reader = plico_formats::open(&fixture("sample.zip")).unwrap();
    for entry in reader.entries() {
        assert!(
            !entry.path.ends_with('/'),
            "目录路径不应保留尾部斜杠：{}",
            entry.path
        );
    }
    assert!(reader.entries().iter().any(|e| e.is_dir && e.path == "docs"));
}

#[test]
fn tar_gz_is_two_layer() {
    let reader = plico_formats::open(&fixture("sample.tar.gz")).unwrap();
    assert_eq!(reader.info().format, "tar.gz");
    assert!(reader.entries().iter().any(|e| e.path.ends_with("readme.txt")));
}

#[test]
fn preview_respects_limit() {
    let reader = plico_formats::open(&fixture("sample.zip")).unwrap();
    let head = reader.read_entry("readme.txt", Some(5), None).unwrap();
    assert_eq!(head.len(), 5);
}

#[test]
fn missing_entry_is_reported() {
    let reader = plico_formats::open(&fixture("sample.zip")).unwrap();
    assert!(reader.read_entry("nope.txt", None, None).is_err());
}

#[test]
fn traversal_fixture_is_rejected_by_sanitizer() {
    // 归档本身能读出来，但每个恶意路径都必须过不了净化这一关：
    // 读取与解压是两件事，P0 就把判断点定下来。
    let reader = plico_formats::open(&fixture("traversal.zip")).unwrap();
    assert!(!reader.entries().is_empty());
    for entry in reader.entries() {
        assert!(
            sanitize_entry_path(&entry.path).is_err(),
            "恶意路径应被拒绝：{}",
            entry.path
        );
    }
}

#[test]
fn corrupt_rar_reports_error_not_success() {
    // RAR 现在能读了（走随包的 7zz），但只有魔数、内容是垃圾时必须报错，
    // 不能假装打开成功再给一张空条目表。
    let tmp = std::env::temp_dir().join("plico-corrupt.rar");
    std::fs::write(&tmp, b"Rar!\x1a\x07\x00rest").unwrap();
    let err = plico_formats::open(&tmp)
        .err()
        .expect("损坏的 rar 应当报错");
    assert!(
        matches!(
            err,
            plico_core::PlicoError::Corrupt(_)
                | plico_core::PlicoError::Other(_)
                | plico_core::PlicoError::Unsupported(_)
        ),
        "意外的错误类型：{err:?}"
    );
    let _ = std::fs::remove_file(&tmp);
}