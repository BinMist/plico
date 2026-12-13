//! P9 覆盖：加密 7z 分卷（以前这条路是被拒绝的）、分卷拼接读取、旧偏好里的明文密码迁移。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::ExtractOptions;
use plico_formats::{create, extract, open_with_password, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p9-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_tree(root: &Path) -> PathBuf {
    let src = root.join("docs");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), b"hello plico\n").unwrap();
    fs::write(src.join("sub/b.txt"), b"second file\n").unwrap();
    // 1 MB 伪随机数据：重复度低，压缩后仍大于一段，保证能切出多段
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let blob: Vec<u8> = (0..1024 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    fs::write(src.join("blob.bin"), &blob).unwrap();
    src
}

/// 加密 + 分卷的 7z：走 7zz 写整包，再切成 `.001/.002`，
/// 用我们自己的读取器从第一段拼回去解开——条目、密码都对得上。
#[test]
fn encrypted_7z_split_roundtrip() {
    if plico_formats::find_7zz().is_none() {
        eprintln!("跳过：本机没有 7zz（加密 7z 写入依赖 7-Zip 二进制）");
        return;
    }

    let dir = temp_dir("encsplit");
    let src = sample_tree(&dir);
    let archive = dir.join("secret.7z");

    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        password: Some("plico-123".to_string()),
        split: Some(512 * 1024),
        ..CreateOptions::default()
    };
    let report = create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();

    assert!(report.parts >= 2, "512 KB 一段应切出多段，实际 {}", report.parts);
    assert_eq!(
        report.dest,
        PathBuf::from(format!("{}.001", archive.display())),
        "第一段应叫 .001"
    );
    assert_eq!(report.outputs.len(), report.parts);
    for part in &report.outputs {
        let size = fs::metadata(part).unwrap().len();
        assert!(size <= 512 * 1024, "每段不应超过设定大小：{part:?} {size}");
    }
    assert!(!archive.exists(), "切完不该留下整包");

    // 第一段当入口，读取器负责把后续段拼回
    let reader = open_with_password(&report.dest, Some("plico-123")).unwrap();
    let info = reader.info();
    let names: Vec<String> = reader
        .entries()
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    assert!(names.iter().any(|n| n == "docs/a.txt"), "条目丢失：{names:?}");
    assert!(info.encrypted, "加密包应标记加密");

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let extracted = extract(
        &report.dest,
        &{
            let mut options = ExtractOptions::new(dest.clone());
            options.password = Some("plico-123".to_string());
            options
        },
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(extracted.files, 3);
    let blob = fs::read(dest.join("docs/blob.bin")).unwrap();
    assert_eq!(blob.len(), 1024 * 1024);
    // 内容逐字节一致才算真的解对了
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let expected: Vec<u8> = (0..1024 * 1024)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect();
    assert_eq!(blob, expected);

    // 密码错就必须失败，不能静默解出乱码
    let wrong = extract(
        &report.dest,
        &{
            let mut options = ExtractOptions::new(dir.join("bad"));
            options.password = Some("nope".to_string());
            options
        },
        &mut |_| {},
        &|| false,
    );
    assert!(wrong.is_err(), "错误密码不该成功");
}