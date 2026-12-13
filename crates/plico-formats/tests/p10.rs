//! P10 覆盖：GBK 条目名。
//!
//! Windows 上的中文压缩工具很常见地直接写 GBK 字节、不置 UTF-8 标志位。
//! 这里手工拼一个最小 zip（store 方式）来复现，不依赖外部打包器。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::ExtractOptions;
use plico_formats::{extract, open};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p10-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// 拼一个 store 方式的最小 zip：`entries` 是 (原始名字字节, 内容)。
fn store_zip(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut central = Vec::new();
    let mut offsets = Vec::new();

    for (name, data) in entries {
        offsets.push(body.len() as u32);
        let crc = crc32(data);
        // 本地头
        put32(&mut body, 0x0403_4b50);
        put16(&mut body, 20);
        put16(&mut body, 0); // flags：刻意不置 UTF-8 位
        put16(&mut body, 0); // store
        put16(&mut body, 0);
        put16(&mut body, 0x0021);
        put32(&mut body, crc);
        put32(&mut body, data.len() as u32);
        put32(&mut body, data.len() as u32);
        put16(&mut body, name.len() as u16);
        put16(&mut body, 0);
        body.extend_from_slice(name);
        body.extend_from_slice(data);
    }

    for ((name, data), offset) in entries.iter().zip(&offsets) {
        put32(&mut central, 0x0201_4b50);
        put16(&mut central, 20);
        put16(&mut central, 20);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0x0021);
        put32(&mut central, crc32(data));
        put32(&mut central, data.len() as u32);
        put32(&mut central, data.len() as u32);
        put16(&mut central, name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, 0);
        put32(&mut central, *offset);
        central.extend_from_slice(name);
    }

    let cd_offset = body.len() as u32;
    let mut out = body;
    out.extend_from_slice(&central);
    put32(&mut out, 0x0605_4b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, central.len() as u32);
    put32(&mut out, cd_offset);
    put16(&mut out, 0);
    out
}

fn gbk_fixture(root: &Path) -> PathBuf {
    let path = root.join("gbk.zip");
    let bytes = store_zip(&[
        ("文档/说明.txt".as_bytes(), b"gbk name\n".as_ref()),
        ("数据.bin".as_bytes(), b"\x00\x01\x02".as_ref()),
        // 纯 ASCII 的条目必须原样保留，不能被 GBK 分支带偏
        (b"plain/ascii.txt", b"ascii\n".as_ref()),
    ]);
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn gbk_names_are_decoded() {
    let root = temp_dir("list");
    let archive = gbk_fixture(&root);
    let reader = open(&archive).unwrap();
    let paths: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(paths.contains(&"文档/说明.txt".to_string()), "{paths:?}");
    assert!(paths.contains(&"数据.bin".to_string()), "{paths:?}");
    assert!(paths.contains(&"plain/ascii.txt".to_string()), "{paths:?}");
    assert_eq!(reader.entries().len(), 3);
}

#[test]
fn gbk_names_extract_and_match() {
    let root = temp_dir("extract");
    let archive = gbk_fixture(&root);
    let dest = root.join("out");
    fs::create_dir_all(&dest).unwrap();

    let mut options = ExtractOptions::new(&dest);
    let mut progress = |_p| {};
    extract(&archive, &options, &mut progress, &|| false).unwrap();
    assert_eq!(
        fs::read_to_string(dest.join("文档/说明.txt")).unwrap(),
        "gbk name\n"
    );
    assert_eq!(fs::read(dest.join("数据.bin")).unwrap(), vec![0, 1, 2]);

    // 按名字精确取单条：名字解码必须和列表里一致，否则这里会一条都匹配不上
    let only_dest = root.join("only");
    fs::create_dir_all(&only_dest).unwrap();
    options.dest = only_dest.clone();
    options.only = Some(vec!["文档/说明.txt".to_string()]);
    extract(&archive, &options, &mut progress, &|| false).unwrap();
    assert!(only_dest.join("文档/说明.txt").exists());
    assert!(!only_dest.join("数据.bin").exists());
}