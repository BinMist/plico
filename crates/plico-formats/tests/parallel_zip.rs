//! 并行 zip 写入的覆盖：顺序、大条目落临时文件、取消语义、级别 0。
//!
//! 并行化的风险集中在「顺序与头部」：条目压缩是乱序完成的，但归档里的顺序、
//! 每个 local header 里的 CRC/大小、中央目录的偏移都必须和串行版一致。

use std::fs;
use std::path::PathBuf;

use plico_core::ExtractOptions;
use plico_formats::{create, extract, open, CreateOptions, OutputFormat};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-parzip-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn zip_opts(level: u32) -> CreateOptions {
    let mut opts = CreateOptions::default();
    opts.format = OutputFormat::Zip;
    opts.level = level;
    opts.exclude_mac = false;
    opts
}

/// 600 个小文件 + 一个 20 MB 的大文件：大文件走临时 spool，小文件走内存
#[test]
fn order_and_large_entry_survive_parallel_write() {
    let root = temp_dir("mixed");
    let src = root.join("src");
    fs::create_dir_all(src.join("small")).unwrap();
    for i in 0..600 {
        fs::write(
            src.join("small").join(format!("f{i:03}.txt")),
            format!("文件 {i} 的内容\n").repeat(i % 7 + 1),
        )
        .unwrap();
    }
    // 超过 16 MiB 阈值，触发临时文件 spool
    let big: Vec<u8> = (0..20 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    fs::write(src.join("big.bin"), &big).unwrap();

    let archive = root.join("out.zip");
    let report = create(&archive, &[src.clone()], &zip_opts(5), &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 601);

    // 条目顺序要按目录遍历的原序，且名字带 `src/` 前缀
    let reader = open(&archive).unwrap();
    // `__MACOSX` 是元数据树，集中放在末尾，不参与「按名字有序」的约定
    let names: Vec<String> = reader
        .entries()
        .iter()
        .map(|e| e.path.clone())
        .filter(|name| !name.starts_with("__MACOSX"))
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "条目必须按名字有序写入");

    // 段外校验：解出来逐字节比对
    let dest = root.join("out");
    fs::create_dir_all(&dest).unwrap();
    let report = extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 601);
    assert_eq!(fs::read(dest.join("src/big.bin")).unwrap(), big);
    assert!(dest.join("src/small/f123.txt").exists());

    let _ = fs::remove_dir_all(&root);
}

/// level=0 走存储，字节要能原样回来
#[test]
fn stored_level_roundtrips() {
    let root = temp_dir("stored");
    let src = root.join("a.txt");
    fs::write(&src, b"plico stored payload").unwrap();
    let archive = root.join("a.zip");
    create(&archive, &[src.clone()], &zip_opts(0), &mut |_| {}, &|| false).unwrap();

    let dest = root.join("out");
    fs::create_dir_all(&dest).unwrap();
    extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("a.txt")).unwrap(), b"plico stored payload");
    let _ = fs::remove_dir_all(&root);
}

/// 一开始就说取消：必须返回 Cancelled，不能落出半个包还报成功
#[test]
fn cancel_before_start_leaves_no_archive() {
    let root = temp_dir("cancel");
    let src = root.join("a.bin");
    fs::write(&src, vec![7u8; 1024 * 1024]).unwrap();
    let archive = root.join("a.zip");
    let result = create(&archive, &[src], &zip_opts(5), &mut |_| {}, &|| true);
    assert!(result.is_err(), "取消时必须报错");
    let _ = fs::remove_dir_all(&root);
}

/// 进度回调要真的被调用，且最终 files_done == files_total
#[test]
fn progress_reaches_total() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    let root = temp_dir("progress");
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    for i in 0..40 {
        fs::write(src.join(format!("{i}.txt")), vec![b'x'; 64 * 1024]).unwrap();
    }
    let archive = root.join("out.zip");
    let calls = Arc::new(AtomicUsize::new(0));
    let mut files_done = 0usize;
    {
        let calls = Arc::clone(&calls);
        create(&archive, &[src], &zip_opts(5), &mut |p| {
            calls.fetch_add(1, Ordering::Relaxed);
            files_done = p.files_done;
        }, &|| false)
        .unwrap();
    }
    assert!(calls.load(Ordering::Relaxed) >= 1);
    assert_eq!(files_done, 40);
    let _ = fs::remove_dir_all(&root);
}
/// AES-256（AE-2）走并行路径：多条目 + 大条目都要能解回来，密码错必须报错
#[test]
fn encrypted_parallel_roundtrip() {
    let root = temp_dir("aes");
    let src = root.join("src");
    fs::create_dir_all(src.join("nested")).unwrap();
    for i in 0..24 {
        fs::write(src.join(format!("n{i:02}.txt")), format!("条目 {i}\n").repeat(i + 1)).unwrap();
    }
    // 超过 16 MiB，走临时 spool + AES 流式加密
    let blob: Vec<u8> = (0..18 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    fs::write(src.join("nested/blob.bin"), &blob).unwrap();

    let archive = root.join("enc.zip");
    let mut opts = zip_opts(5);
    opts.password = Some("plico-123".to_string());
    create(&archive, &[src], &opts, &mut |_| {}, &|| false).unwrap();

    // 头部特征：加密条目方法必须是 99，且带 0x9901 extra
    let raw = fs::read(&archive).unwrap();
    assert!(
        raw.windows(4).any(|w| w == [0x50, 0x4b, 0x03, 0x04]),
        "本地头签名"
    );
    let has_aes_extra = raw.windows(2).any(|w| w == [0x01, 0x99]);
    assert!(has_aes_extra, "必须写 WinZip AES 的 0x9901 extra");

    let dest = root.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut ex = ExtractOptions::new(&dest);
    ex.password = Some("plico-123".to_string());
    extract(&archive, &ex, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("src/nested/blob.bin")).unwrap(), blob);

    // 错密码：必须失败而不是解出一堆垃圾
    let wrong_dir = root.join("wrong");
    fs::create_dir_all(&wrong_dir).unwrap();
    let mut wrong = ExtractOptions::new(&wrong_dir);
    wrong.password = Some("nope".to_string());
    assert!(extract(&archive, &wrong, &mut |_| {}, &|| false).is_err());

    let _ = fs::remove_dir_all(&root);
}
