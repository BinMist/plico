//! P21：zip 解压并行化后的行为回归。
//!
//! 关注点不是「更快」（那由 `bench_zip.rs` 手动量），而是并行以后不该变的东西：
//! 内容正确、同名条目照样改名、取消照样不留半截文件。

use std::fs;
use std::path::{Path, PathBuf};
use plico_core::{ConflictPolicy, ExtractOptions, PlicoError};
use plico_formats::{create, extract, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p21-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn never_cancel() -> bool {
    false
}

fn zip_of(dir: &Path, sources: &[PathBuf], name: &str, level: u32) -> PathBuf {
    let out = dir.join(name);
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level,
        exclude_mac: false,
        ..CreateOptions::default()
    };
    create(&out, sources, &options, &mut |_| {}, &|| false).unwrap();
    out
}

#[test]
fn many_files_come_out_intact() {
    let dir = temp_dir("many");
    let src = dir.join("src");
    fs::create_dir_all(src.join("nested")).unwrap();
    // 150 个文件：足够让解压真的走多线程，又不至于把测试拖慢
    for index in 0..150 {
        let body = format!("entry #{index} ").repeat(200 + index);
        fs::write(src.join(format!("f{index:03}.txt")), body.as_bytes()).unwrap();
    }
    fs::write(src.join("nested/deep.bin"), vec![7u8; 4096]).unwrap();

    let archive = zip_of(&dir, &[src.clone()], "many.zip", 5);
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let report = extract(&archive, &ExtractOptions::new(&dest), &mut |_| {}, &never_cancel).unwrap();

    assert_eq!(report.files, 151);
    for index in [0usize, 1, 77, 149] {
        let want = format!("entry #{index} ").repeat(200 + index);
        let got = fs::read(dest.join("src").join(format!("f{index:03}.txt"))).unwrap();
        assert_eq!(String::from_utf8(got).unwrap(), want, "第 {index} 条内容不对");
    }
    assert_eq!(fs::read(dest.join("src/nested/deep.bin")).unwrap().len(), 4096);
}

/// 同名条目：串行时第二个会 `stat` 到第一个，从而被改名；并行时得靠占位表。
#[test]
fn duplicate_names_get_renamed_not_clobbered() {
    let dir = temp_dir("dup");
    let archive = dir.join("dup.zip");
    // `zip` crate 自己按名字去重，同名条目拼不出来；用 `./` 前缀造出「两个不同的
    // 条目名、归一化之后落到同一个文件」的情形，正好覆盖占位表那条路。
    build_stored_zip(&archive, &[("dup.txt", b"first"), ("./dup.txt", b"second")]);

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Rename;
    extract(&archive, &options, &mut |_| {}, &never_cancel).unwrap();

    let first = fs::read(dest.join("dup.txt")).unwrap();
    let second = fs::read(dest.join("dup (1).txt")).unwrap();
    let mut bodies = vec![first, second];
    bodies.sort();
    assert_eq!(bodies, vec![b"first".to_vec(), b"second".to_vec()]);
}

#[test]
fn cancel_leaves_no_partial_files() {
    let dir = temp_dir("cancel");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    // 64 MB（只存储）就够跑一阵子：以前是 160 MB，碰上磁盘吃紧的机器会把盘写满，
    // 取消压根没机会触发，测试反而挂在这里
    for index in 0..16 {
        fs::write(src.join(format!("bulk{index:02}.bin")), vec![index as u8; 4 * 1024 * 1024]).unwrap();
    }
    let archive = zip_of(&dir, &[src.clone()], "bulk.zip", 0);

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    // 用时间而不是字节数来触发：进度回调 50ms 才来一次，小包还没等到就已经解完了
    let start = std::time::Instant::now();
    let outcome = extract(
        &archive,
        &ExtractOptions::new(&dest),
        &mut |_| {},
        &move || start.elapsed() > std::time::Duration::from_millis(12),
    );

    assert!(matches!(outcome, Err(PlicoError::Cancelled)), "应当取消：{outcome:?}");
    let leftovers: Vec<PathBuf> = fs::read_dir(&dest)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.to_string_lossy().contains(".plico-part")
                || p.read_dir()
                    .map(|_| false)
                    .unwrap_or(false)
        })
        .collect();
    assert!(leftovers.is_empty(), "取消后不该留临时文件：{leftovers:?}");
}

/// 手搓一个「只存储」的 zip：`zip` crate 的写入器不肯造同名条目，只能自己拼字节。
fn build_stored_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut body = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = body.len() as u32;
        let crc = crc32(data);
        push_u32(&mut body, 0x0403_4b50);
        push_u16(&mut body, 20); // version needed
        push_u16(&mut body, 0); // flags
        push_u16(&mut body, 0); // stored
        push_u16(&mut body, 0); // time
        push_u16(&mut body, 0x21); // 1980-01-01
        push_u32(&mut body, crc);
        push_u32(&mut body, data.len() as u32);
        push_u32(&mut body, data.len() as u32);
        push_u16(&mut body, name.len() as u16);
        push_u16(&mut body, 0); // extra
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(data);

        push_u32(&mut central, 0x0201_4b50);
        push_u16(&mut central, 20); // made by
        push_u16(&mut central, 20); // needed
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0);
        push_u16(&mut central, 0x21);
        push_u32(&mut central, crc);
        push_u32(&mut central, data.len() as u32);
        push_u32(&mut central, data.len() as u32);
        push_u16(&mut central, name.len() as u16);
        push_u16(&mut central, 0); // extra
        push_u16(&mut central, 0); // comment
        push_u16(&mut central, 0); // disk
        push_u16(&mut central, 0); // internal attr
        push_u32(&mut central, 0); // external attr
        push_u32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = body.len() as u32;
    let cd_size = central.len() as u32;
    body.extend_from_slice(&central);

    push_u32(&mut body, 0x0605_4b50);
    push_u16(&mut body, 0); // disk
    push_u16(&mut body, 0); // cd disk
    push_u16(&mut body, entries.len() as u16);
    push_u16(&mut body, entries.len() as u16);
    push_u32(&mut body, cd_size);
    push_u32(&mut body, cd_offset);
    push_u16(&mut body, 0); // comment

    fs::write(path, body).unwrap();
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}