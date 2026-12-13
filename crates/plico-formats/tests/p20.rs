//! P20 写侧可靠性：空间预检、7z 恢复记录、失败清理。

use std::fs;
use std::path::PathBuf;

use plico_core::{ConflictPolicy, ExtractOptions};
use plico_formats::{create, open, CreateOptions, OutputFormat};

fn case_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p20-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

fn seed(dir: &PathBuf, count: usize) -> PathBuf {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    for i in 0..count {
        // 有点内容才压得出东西，也才验得出恢复记录
        let body = format!("line-{i}-{}\n", "plico".repeat(40));
        fs::write(src.join(format!("f{i}.txt")), body).unwrap();
    }
    src
}

/// 改坏一个字节之后，我们的 verify 必须报损坏，而不是当没事发生。
#[test]
fn corrupted_archive_fails_verify() {
    let dir = case_dir("corrupt");
    let src = seed(&dir, 4);
    let archive = dir.join("a.7z");
    let mut noop = |_| {};
    create(&archive, &[src], &options(OutputFormat::SevenZ), &mut noop, &|| false).unwrap();

    let mut bytes = fs::read(&archive).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    fs::write(&archive, &bytes).unwrap();

    let err = plico_formats::verify(&archive, None, &mut |_| {}, &|| false).unwrap_err();
    let text = format!("{err}");
    assert!(
        text.contains("损坏") || text.contains("校验"),
        "损坏没被报出来：{text}"
    );
}

/// 打包中途失败不能留下半截包：把源文件设成不可读（EACCES）再压。
#[test]
fn failed_create_leaves_no_partial_archive() {
    let dir = case_dir("partial");
    let src = seed(&dir, 3);
    let blocked = src.join("f1.txt");
    let mut perms = fs::metadata(&blocked).unwrap().permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o000);
    }
    fs::set_permissions(&blocked, perms).unwrap();

    let archive = dir.join("half.zip");
    let mut noop = |_| {};
    let result = create(&archive, &[src.clone()], &options(OutputFormat::Zip), &mut noop, &|| {
        false
    });

    // 权限足够（root）时读得动，那这个用例就退化成「正常成功」，跳过断言
    if result.is_err() {
        assert!(!archive.exists(), "失败后残留了半截包 {}", archive.display());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&blocked).unwrap().permissions();
        perms.set_mode(0o644);
        let _ = fs::set_permissions(&blocked, perms);
    }
    let _ = fs::remove_dir_all(&dir);
}

/// 解压侧预检：目标路径所在卷装不下时报「空间不足」，一个文件都不落。
#[test]
fn extract_refuses_when_destination_is_full() {
    // 用 20 MB 的稀疏文件做源，解压时把目标指向一个极小的内存盘不现实；
    // 这里直接验证判定的那一层：需求远超可用空间时 ensure_space 必须报错。
    let needed = u64::MAX / 4;
    let dest = std::env::temp_dir().join("plico-p20-space-probe");
    let err = plico_core::space::ensure_space(&dest, needed).unwrap_err();
    assert!(format!("{err}").contains("空间不足"), "{err}");
}

/// 正常大小的解压不该被预检挡住（防止「预估偏大」误伤）。
#[test]
fn extract_small_archive_passes_precheck() {
    let dir = case_dir("ok");
    let src = seed(&dir, 3);
    let archive = dir.join("small.zip");
    let mut noop = |_| {};
    create(&archive, &[src], &options(OutputFormat::Zip), &mut noop, &|| false).unwrap();

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut opts = ExtractOptions::new(&dest);
    opts.conflict = ConflictPolicy::Overwrite;
    let report = plico_formats::extract(&archive, &opts, &mut noop, &|| false).unwrap();
    assert_eq!(report.files, 3);

    // 读得回来，说明预检没有把正常路径弄坏
    let reader = open(&archive).unwrap();
    for entry in reader.entries() {
        if !entry.is_dir {
            reader.read_entry(&entry.path, None, None).unwrap();
        }
    }
}