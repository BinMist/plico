//! zip64 链路：本机磁盘造不出 >4 GiB 语料，用 `PLICO_FORCE_ZIP64` 把每条记录
//! 都按 64 位写一遍，覆盖扩展字段、中央目录偏移与 zip64 EOCD 三段。
//!
//! 单独一个测试文件是为了让环境变量只影响这个进程：cargo 的多线程测试里改
//! 全局环境变量会串到别的用例上。

use std::fs;
use std::path::PathBuf;

use plico_formats::{create, extract, CreateOptions, OutputFormat};
use plico_core::ExtractOptions;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-zip64-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn forced_zip64_writes_readable_archive() {
    std::env::set_var("PLICO_FORCE_ZIP64", "1");
    let dir = temp_dir("write");
    let src = dir.join("src");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::write(src.join("a.txt"), b"zip64 payload").unwrap();
    fs::write(src.join("nested/b.bin"), vec![7u8; 4096]).unwrap();

    let archive = dir.join("z64.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 1,
        ..CreateOptions::default()
    };
    create(&archive, &[src.clone()], &options, &mut |_| {}, &|| false).unwrap();
    std::env::remove_var("PLICO_FORCE_ZIP64");

    // zip64 EOCD 与 locator 都该在场
    let bytes = fs::read(&archive).unwrap();
    assert!(
        bytes.windows(4).any(|w| w == [0x50, 0x4b, 0x06, 0x06]),
        "缺 zip64 EOCD"
    );
    assert!(
        bytes.windows(4).any(|w| w == [0x50, 0x4b, 0x06, 0x07]),
        "缺 zip64 locator"
    );

    let dest = dir.join("out");
    let extract_options = ExtractOptions::new(&dest);
    extract(&archive, &extract_options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("src/a.txt")).unwrap(), b"zip64 payload".to_vec());
    assert_eq!(fs::read(dest.join("src/nested/b.bin")).unwrap(), vec![7u8; 4096]);
}
