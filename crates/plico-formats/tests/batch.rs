//! 批量建包（`each`）：每个源各自成包；单个源失败只计数、不断整批。

use std::fs;
use std::path::{Path, PathBuf};

use plico_formats::{create, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-batch-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample(root: &Path, name: &str) -> PathBuf {
    let src = root.join(name);
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), format!("{name}\n")).unwrap();
    src
}

fn each_options() -> CreateOptions {
    CreateOptions {
        format: OutputFormat::SevenZ,
        each: true,
        ..CreateOptions::default()
    }
}

/// 三个源 → 三个包，各自只装自己那一份，命名取源目录名。
#[test]
fn each_makes_one_archive_per_source() {
    let dir = temp_dir("ok");
    let a = sample(&dir, "a");
    let b = sample(&dir, "b");
    let c = sample(&dir, "c");
    // archive 只是「落在哪个目录」的载体，名字由每个源自己决定
    let archive = dir.join("batch.7z");

    let mut progress = |_p| {};
    let report = create(
        &archive,
        &[a, b, c],
        &each_options(),
        &mut progress,
        &|| false,
    )
    .expect("整批应当成功");

    assert_eq!(report.outputs.len(), 3, "三个源应产出三个包");
    assert_eq!(report.failed, 0);
    for name in ["a", "b", "c"] {
        let out = dir.join(format!("{name}.7z"));
        assert!(out.exists(), "缺少 {name}.7z");
        let reader = plico_formats::open(&out).expect("产物应可读取");
        let entries = reader.entries();
        // 7z 走 7zz 的清单模式：非空目录不写条目（写进去 7zz 就会整棵重扫，
        // 既会把用户的排除规则扫回来，也会踩到符号链接环），空目录仍然保留
        assert_eq!(entries.len(), 1, "{name}.7z 应只有它下面那一个文件");
        assert!(
            entries.iter().all(|e| e.path.starts_with(name)),
            "{name}.7z 里应只有 {name} 这一支"
        );
    }
    // 混合批不应留下那个占位名字的空包
    assert!(!dir.join("batch.7z").exists(), "每个源各自成包时不该再有合集");
}

/// 一个坏源（不存在的路径）不该拖垮整批：其余照建，失败只记账。
#[test]
fn each_keeps_going_when_one_source_fails() {
    let dir = temp_dir("partial");
    let good = sample(&dir, "good");
    let missing = dir.join("nope");
    let archive = dir.join("batch.7z");

    let mut progress = |_p| {};
    let report = create(
        &archive,
        &[good, missing],
        &each_options(),
        &mut progress,
        &|| false,
    )
    .expect("有源成功就不算整批失败");

    assert_eq!(report.outputs.len(), 1, "好源应照建");
    assert_eq!(report.failed, 1, "坏源应计一次失败");
    assert!(dir.join("good.7z").exists());
}

/// 全都失败时报错，而不是回一个「已创建 0 个包」的假成功。
#[test]
fn each_all_failed_is_error() {
    let dir = temp_dir("allfail");
    let archive = dir.join("batch.7z");
    let mut progress = |_p| {};
    let result = create(
        &archive,
        &[dir.join("nope1"), dir.join("nope2")],
        &each_options(),
        &mut progress,
        &|| false,
    );
    assert!(result.is_err(), "一个包都没建成时应返回错误");
}