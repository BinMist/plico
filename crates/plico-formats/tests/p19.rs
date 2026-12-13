//! P19 格式面：lzma / lzip / brotli / lz4 单流读写，以及 ISO 只读。
//!
//! 单流这四种都能自往返（写出去再读回来比对内容），不依赖系统里装了什么。
//! ISO 需要一个样本：用随包的 `7zz` 现造一个（`7zz a -tiso`），没 7zz 就跳过。

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use plico_core::{ConflictPolicy, ExtractOptions};
use plico_formats::{create, open, CreateOptions, OutputFormat};

fn case_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p19-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn stream_options(format: OutputFormat) -> CreateOptions {
    CreateOptions {
        format,
        level: 6,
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

fn extract_options(dest: &PathBuf) -> ExtractOptions {
    let mut options = ExtractOptions::new(dest.clone());
    options.conflict = ConflictPolicy::Overwrite;
    options
}

/// 写一个单流包再解回来，内容必须逐字节一致。
fn roundtrip(tag: &str, format: OutputFormat, ext: &str) {
    let dir = case_dir(tag);
    let source = dir.join("payload.bin");
    // 有重复段也有随机段：既压得出东西，又能暴露「少一段」的错误
    let mut body = Vec::new();
    for i in 0..4096u32 {
        body.extend_from_slice(b"plico-lz-");
        body.extend_from_slice(&i.to_le_bytes());
    }
    fs::write(&source, &body).unwrap();

    let archive = dir.join(format!("out.{ext}"));
    let mut noop = |_| {};
    let cancel = || false;
    create(&archive, &[source.clone()], &stream_options(format), &mut noop, &cancel).unwrap();
    assert!(archive.is_file(), "{tag}: 产物没落盘");

    let reader = open(&archive).unwrap();
    assert_eq!(reader.entries().len(), 1, "{tag}: 单流应当只有一个条目");
    let got = reader
        .read_entry(&reader.entries()[0].path, None, None)
        .unwrap();
    assert_eq!(got, body, "{tag}: 往返内容不一致");

    // 走一遍真正的解压路径，确认落盘也正常
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut progress = |_| {};
    let options = extract_options(&dest);
    let report = plico_formats::extract(&archive, &options, &mut progress, &cancel).unwrap();
    assert_eq!(report.files, 1, "{tag}: 解出条目数不对");
    let landed = dest.join("payload");
    let landed = if landed.is_file() {
        landed
    } else {
        dest.join(reader.entries()[0].path.clone())
    };
    assert_eq!(fs::read(landed).unwrap(), body, "{tag}: 落盘内容不一致");
}

#[test]
fn lzma_roundtrip() {
    roundtrip("lzma", OutputFormat::Lzma, "lzma");
}

#[test]
fn lzip_roundtrip() {
    roundtrip("lzip", OutputFormat::Lzip, "lz");
}

#[test]
fn brotli_roundtrip() {
    roundtrip("brotli", OutputFormat::Brotli, "br");
}

#[test]
fn lz4_roundtrip() {
    roundtrip("lz4", OutputFormat::Lz4, "lz4");
}

/// 单流格式装不下目录，要给出明确提示而不是写出一个坏包。
#[test]
fn stream_rejects_directory() {
    let dir = case_dir("stream-dir");
    let inner = dir.join("folder");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("a.txt"), b"x").unwrap();
    let archive = dir.join("out.lz4");
    let mut noop = |_| {};
    let err = create(
        &archive,
        &[inner.clone()],
        &stream_options(OutputFormat::Lz4),
        &mut noop,
        &|| false,
    )
    .unwrap_err();
    let text = format!("{err}");
    assert!(text.contains("文件夹") || text.contains("单个文件"), "提示不明确：{text}");
    assert!(!archive.exists(), "失败时不该留下半成品");
}

/// ISO：用 7zz 造样本 → 列条目 → 读单文件 → 解整个镜像。
#[test]
fn reads_iso_via_7zz() {
    let Some(cli) = plico_formats::find_7zz() else {
        eprintln!("没有 7zz，跳过 ISO 用例");
        return;
    };
    let dir = case_dir("iso");
    let src = dir.join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("hello.txt"), b"hello iso").unwrap();
    fs::write(src.join("sub/inner.txt"), b"inner").unwrap();

    // 7-Zip 只能读 ISO，造不出来；macOS 自带 hdiutil 可以（其他平台直接跳过）
    let iso = dir.join("sample.iso");
    let built = match std::process::Command::new("hdiutil")
        .arg("makehybrid")
        .arg("-iso")
        .arg("-joliet")
        .arg("-quiet")
        .arg("-o")
        .arg(&iso)
        .arg(&src)
        .status()
    {
        Ok(status) => status,
        Err(err) => {
            eprintln!("没有 hdiutil（{err}），跳过 ISO 用例");
            return;
        }
    };
    assert!(built.success(), "hdiutil 造 ISO 失败");
    let _ = cli;

    let reader = open(&iso).unwrap();
    assert_eq!(reader.info().format, "iso");
    let names: Vec<&str> = reader.entries().iter().map(|e| e.path.as_str()).collect();
    assert!(names.iter().any(|n| n.ends_with("hello.txt")), "条目表缺 hello.txt：{names:?}");

    let entry = reader
        .entries()
        .iter()
        .find(|e| e.path.ends_with("hello.txt"))
        .unwrap()
        .path
        .clone();
    let mut buf = Vec::new();
    // 7zz 的 -so 直接吐内容，不做大小限制时读到的就是全量
    let mut stream = std::io::Cursor::new(reader.read_entry(&entry, None, None).unwrap());
    stream.read_to_end(&mut buf).unwrap();
    assert_eq!(buf, b"hello iso");

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let mut progress = |_| {};
    let options = extract_options(&dest);
    plico_formats::extract(&iso, &options, &mut progress, &|| false).unwrap();
    assert!(dest.join("hello.txt").is_file(), "解出的文件不在预期位置");
}
/// 与系统工具互操作：我们用 CLI 造包，系统工具解；系统工具造包，我们解。
/// 工具不在就跳过（CI 上不一定装了 brotli / lz4）。
fn tool(name: &str) -> Option<PathBuf> {
    for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        let path = PathBuf::from(dir).join(name);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn write_payload(dir: &PathBuf) -> (PathBuf, Vec<u8>) {
    let source = dir.join("payload.txt");
    let mut body = Vec::new();
    for i in 0..2048u32 {
        body.extend_from_slice(format!("line-{i}-plico-interop\n").as_bytes());
    }
    fs::write(&source, &body).unwrap();
    (source, body)
}

#[test]
fn lzma_interops_with_xz() {
    let Some(xz) = tool("xz") else {
        eprintln!("没有 xz，跳过");
        return;
    };
    let dir = case_dir("x-interop-lzma");
    let (source, body) = write_payload(&dir);
    let archive = dir.join("out.lzma");
    let mut noop = |_| {};
    create(&archive, &[source], &stream_options(OutputFormat::Lzma), &mut noop, &|| false).unwrap();

    let out = std::process::Command::new(&xz)
        .arg("-dc")
        .arg("--format=lzma")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(out.status.success(), "xz 解不了我们的 .lzma");
    assert_eq!(out.stdout, body, "xz 解出来的内容不一致");
}

#[test]
fn brotli_interops_with_brotli() {
    let Some(cli) = tool("brotli") else {
        eprintln!("没有 brotli，跳过");
        return;
    };
    let dir = case_dir("x-interop-br");
    let (source, body) = write_payload(&dir);
    let archive = dir.join("out.br");
    let mut noop = |_| {};
    create(&archive, &[source], &stream_options(OutputFormat::Brotli), &mut noop, &|| false).unwrap();

    let out = std::process::Command::new(&cli)
        .arg("-dc")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(out.status.success(), "brotli 解不了我们的 .br");
    assert_eq!(out.stdout, body, "brotli 解出来的内容不一致");
}

#[test]
fn lz4_interops_with_lz4() {
    let Some(cli) = tool("lz4") else {
        eprintln!("没有 lz4，跳过");
        return;
    };
    let dir = case_dir("x-interop-lz4");
    let (source, body) = write_payload(&dir);
    let archive = dir.join("out.lz4");
    let mut noop = |_| {};
    create(&archive, &[source], &stream_options(OutputFormat::Lz4), &mut noop, &|| false).unwrap();

    let out = std::process::Command::new(&cli)
        .arg("-dc")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(out.status.success(), "lz4 解不了我们的 .lz4");
    assert_eq!(out.stdout, body, "lz4 解出来的内容不一致");
}

/// 反方向：系统工具造的包，我们要能读。
#[test]
fn reads_streams_made_by_system_tools() {
    let dir = case_dir("x-interop-in");
    let (source, body) = write_payload(&dir);
    let mut noop = |_: plico_core::Progress| {};
    let _ = &mut noop;

    // xz 的 lzip 编码：`xz --format=lzip`
    if let Some(xz) = tool("xz") {
        let archive = dir.join("in.lz");
        let ok = std::process::Command::new(&xz)
            .arg("-zk")
            .arg("--format=lzip")
            .arg("-c")
            .arg(&source)
            .output()
            .unwrap();
        if ok.status.success() {
            fs::write(&archive, &ok.stdout).unwrap();
            let reader = open(&archive).unwrap();
            let got = reader.read_entry(&reader.entries()[0].path, None, None).unwrap();
            assert_eq!(got, body, "读不了 xz 造的 lzip 包");
        }
    }

    if let Some(cli) = tool("lz4") {
        let archive = dir.join("in.lz4");
        let ok = std::process::Command::new(&cli)
            .arg("-c")
            .arg(&source)
            .output()
            .unwrap();
        if ok.status.success() {
            fs::write(&archive, &ok.stdout).unwrap();
            let reader = open(&archive).unwrap();
            let got = reader.read_entry(&reader.entries()[0].path, None, None).unwrap();
            assert_eq!(got, body, "读不了 lz4 造的包");
        }
    }
}
