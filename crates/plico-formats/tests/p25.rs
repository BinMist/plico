//! P25 覆盖：7z 写入默认走 7zz 之后，行为要与内置 writer 对齐。
//!
//! 这里钉三件事：空目录还在、.DS_Store / ._* 被排除、符号链接按「跳过」处理
//! （7zz 默认是跟随链接，必须显式排除，否则等于把链接目标打进包）。
//!
//! 没有 7zz 就跳过——CI 或用户机器上未必有，内置 writer 由别的测试覆盖。

use std::fs;
use std::path::PathBuf;

use plico_formats::{create, open, CreateOptions, OutputFormat, SymlinkPolicy};

fn have_7zz() -> bool {
    std::env::var_os("PLICO_7ZZ")
        .map(|path| std::path::Path::new(&path).is_file())
        .unwrap_or(false)
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p25-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn seven_zip_via_7zz_matches_builtin_behavior() {
    if !have_7zz() {
        eprintln!("跳过：没有 PLICO_7ZZ");
        return;
    }
    let root = temp_dir("7zz");
    let src = root.join("src");
    fs::create_dir_all(src.join("empty")).unwrap();
    fs::write(src.join("a.txt"), b"hello").unwrap();
    fs::write(src.join(".DS_Store"), b"junk").unwrap();
    fs::write(src.join("._a.txt"), b"meta").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", src.join("link.txt")).unwrap();

    let archive = root.join("out.7z");
    let mut opts = CreateOptions::default();
    opts.format = OutputFormat::SevenZ;
    opts.level = 1;
    opts.exclude_mac = true;
    opts.symlinks = SymlinkPolicy::Skip;
    create(&archive, &[src], &opts, &mut |_| {}, &|| false).unwrap();

    let reader = open(&archive).unwrap();
    let names: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(
        names.iter().any(|n| n.contains("empty")),
        "空目录必须留在包里：{names:?}"
    );
    assert!(names.iter().any(|n| n.ends_with("a.txt")));
    assert!(
        !names.iter().any(|n| n.contains(".DS_Store") || n.contains("._a.txt")),
        "Mac 元数据必须排除：{names:?}"
    );
    assert!(
        !names.iter().any(|n| n.contains("link.txt")),
        "「跳过符号链接」不能把链接目标打进去：{names:?}"
    );

    let _ = fs::remove_dir_all(&root);
}