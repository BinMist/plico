//! 自定义排除规则：`*` / `?` 通配，按相对路径、文件名、路径段三套口径匹配。

use std::fs;
use std::path::PathBuf;

use plico_core::ExtractOptions;
use plico_formats::{create, extract, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-exclude-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn excluded_patterns_stay_out_of_the_archive() {
    let dir = temp_dir("zip");
    let src = dir.join("src");
    fs::create_dir_all(src.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(src.join("keep")).unwrap();
    fs::write(src.join("a.txt"), b"a").unwrap();
    fs::write(src.join("debug.log"), b"log").unwrap();
    fs::write(src.join("keep/b.txt"), b"b").unwrap();
    fs::write(src.join("node_modules/pkg/index.js"), b"js").unwrap();

    let archive = dir.join("out.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 1,
        exclude: vec!["*.log".to_string(), "node_modules".to_string()],
        ..CreateOptions::default()
    };
    create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();

    let dest = dir.join("out");
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert!(dest.join("src/a.txt").exists());
    assert!(dest.join("src/keep/b.txt").exists());
    // 通配命中的文件
    assert!(!dest.join("src/debug.log").exists());
    // 只写目录名，任意层级都该命中
    assert!(!dest.join("src/node_modules").exists());
}

#[test]
fn glob_matches_paths_and_basenames() {
    use plico_formats::create::is_excluded;
    let patterns = vec!["*.tmp".to_string(), "build".to_string(), "a/?/c".to_string()];
    assert!(is_excluded("x/y/z.tmp", &patterns));
    assert!(is_excluded("build", &patterns));
    assert!(is_excluded("proj/sub/build", &patterns));
    assert!(is_excluded("a/b/c", &patterns));
    assert!(!is_excluded("proj/index.js", &patterns));
    assert!(!is_excluded("notes.tmp.md", &patterns));
}
