//! P8 覆盖：压缩档位、7z 固实、符号链接策略、与 7-Zip 的 AES zip 互操作。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use plico_core::ExtractOptions;
use plico_formats::{create, extract, open, CreateOptions, OutputFormat, SymlinkPolicy};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p8-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample_tree(root: &Path) -> PathBuf {
    let src = root.join("docs");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), b"hello plico\n").unwrap();
    fs::write(src.join("sub/b.txt"), b"second file\n").unwrap();
    src
}

fn options(format: OutputFormat) -> CreateOptions {
    CreateOptions {
        format,
        ..CreateOptions::default()
    }
}

/// 固实 7z：`-ms=on` 走 7zz，产物能被 7-Zip 判成固实包，也能被我们自己读回。
#[test]
fn solid_7z_roundtrip() {
    let Some(sevenz) = plico_formats::find_7zz() else {
        eprintln!("跳过：本机没有 7zz（固实写入依赖 7-Zip 二进制）");
        return;
    };

    let dir = temp_dir("solid");
    let src = sample_tree(&dir);
    let archive = dir.join("solid.7z");

    let mut opts = options(OutputFormat::SevenZ);
    opts.solid = true;
    // 极限档：0/1/3/5/7/9 里的最后一档
    opts.level = 9;
    create(&archive, &[src], &opts, &mut |_| {}, &|| false).unwrap();

    // 7-Zip 自己认得的固实包
    let listing = Command::new(&sevenz)
        .arg("l")
        .arg("-slt")
        .arg(&archive)
        .output()
        .expect("跑 7zz l");
    assert!(listing.status.success(), "7zz 列不出固实包");
    let text = String::from_utf8_lossy(&listing.stdout);
    assert!(text.contains("Solid = +"), "应是固实包：\n{text}");

    let reader = open(&archive).unwrap();
    assert_eq!(reader.entries().iter().filter(|e| !e.is_dir).count(), 2);

    let dest = dir.join("out");
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");
}

/// 符号链接：默认跳过、跟随目标时按普通文件/目录收（且成环不会炸）。
#[test]
fn symlink_policies() {
    let dir = temp_dir("symlink");
    let src = sample_tree(&dir);
    std::os::unix::fs::symlink(src.join("a.txt"), src.join("link-file.txt")).unwrap();
    std::os::unix::fs::symlink(src.join("sub"), src.join("link-dir")).unwrap();
    // 指向自己的环：跟随策略必须靠 visited 集合停下来
    std::os::unix::fs::symlink(&src, src.join("link-self")).unwrap();

    let mut opts = options(OutputFormat::Zip);
    opts.symlinks = SymlinkPolicy::Skip;
    let skipped_archive = dir.join("skip.zip");
    let report = create(&skipped_archive, &[src.clone()], &opts, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 2, "只该收两个真文件");
    assert_eq!(report.skipped, 3, "三个链接都算跳过");

    let follow_archive = dir.join("follow.zip");
    opts.symlinks = SymlinkPolicy::Follow;
    let report = create(&follow_archive, &[src], &opts, &mut |_| {}, &|| false).unwrap();
    assert!(report.files >= 4, "跟随链接后至少多出 link-file 与 link-dir 下的文件");

    let names: Vec<String> = open(&follow_archive)
        .unwrap()
        .entries()
        .into_iter()
        .map(|e| e.path.clone())
        .collect();
    assert!(names.iter().any(|n| n == "docs/link-file.txt"), "{names:?}");
    assert!(names.iter().any(|n| n == "docs/link-dir/b.txt"), "{names:?}");
}

/// 只有 7z 能保留链接，其它格式要明确报错而不是悄悄跳过。
#[test]
fn store_symlink_rejected_for_zip() {
    let dir = temp_dir("store-zip");
    let src = sample_tree(&dir);
    let mut opts = options(OutputFormat::Zip);
    opts.symlinks = SymlinkPolicy::Store;
    let err = create(&dir.join("x.zip"), &[src], &opts, &mut |_| {}, &|| false).unwrap_err();
    assert!(format!("{err}").contains("只有 7z"), "{err}");
}

/// AES zip 双向互通：我们写的 7-Zip 能解，7-Zip 写的我们能解。
#[test]
fn zip_aes_interop_with_7zz() {
    let Some(sevenz) = plico_formats::find_7zz() else {
        eprintln!("跳过：本机没有 7zz（AES 互通要它来交叉验证）");
        return;
    };

    let dir = temp_dir("aes");
    let src = sample_tree(&dir);

    // 1. 我们写 → 7zz 校验
    let ours = dir.join("ours.zip");
    let mut opts = options(OutputFormat::Zip);
    opts.password = Some("plico-123".to_string());
    create(&ours, &[src.clone()], &opts, &mut |_| {}, &|| false).unwrap();

    let status = Command::new(&sevenz)
        .arg("t")
        .arg("-pplico-123")
        .arg(&ours)
        .status()
        .expect("跑 7zz t");
    assert!(status.success(), "7-Zip 校验我们写的 AES zip 失败");

    // 2. 7zz 写 → 我们解
    let theirs = dir.join("theirs.zip");
    let output = Command::new(&sevenz)
        .arg("a")
        .arg("-tzip")
        .arg("-mem=AES256")
        .arg("-pplico-123")
        .arg(&theirs)
        .arg("docs")
        .current_dir(&dir)
        .output()
        .expect("跑 7zz a");
    assert!(output.status.success(), "7-Zip 写 AES zip 失败");

    let dest = dir.join("out");
    let mut extract_opts = ExtractOptions::new(&dest);
    extract_opts.password = Some("plico-123".to_string());
    extract(&theirs, &extract_opts, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
}