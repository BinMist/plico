//! P28：macOS 扩展属性保真（Finder 彩色标签、下载来源、资源叉）。
//!
//! 钉四件事：zip 打包会多出 `__MACOSX/…/._name` 记录；解压时这条记录不会
//! 变成磁盘上的垃圾文件；解回来的属性与原来一致；tar 走 pax 也能往返。
//! 关掉开关就一点元数据都不写。
//!
//! xattr 只有 macOS 有，别的系统上这一族测试直接返回——它们验证的东西在
//! 那些平台不存在，跑起来只会假绿。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::ExtractOptions;
use plico_formats::{create, extract, xattr, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p28-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn never_cancel() -> bool {
    false
}

/// 写一条自定义属性，用来做往返比对。Finder 标签那种二进制 plist 不必造，
/// 名字能列出来、值能原样回来就说明通道是通的。
fn tag(path: &Path, value: &[u8]) -> bool {
    xattr::write(path, &[("user.demo".to_string(), value.to_vec())]) == 1
}

fn demo_value(path: &Path) -> Option<Vec<u8>> {
    xattr::read(path)
        .into_iter()
        .find(|(name, _)| name == "user.demo")
        .map(|(_, value)| value)
}

fn build(dir: &Path, format: OutputFormat, name: &str, keep_xattrs: bool) -> PathBuf {
    let src = dir.join("src");
    if !src.exists() {
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("a.txt"), b"plain content").unwrap();
        fs::write(src.join("nested/deep.txt"), b"deep content").unwrap();
    }
    let out = dir.join(name);
    let options = CreateOptions {
        format,
        level: 1,
        exclude_mac: false,
        keep_xattrs,
        ..CreateOptions::default()
    };
    create(&out, &[src], &options, &mut |_| {}, &never_cancel).unwrap();
    out
}

fn unzip(dir: &Path, archive: &Path, tag: &str) -> PathBuf {
    let dest = dir.join(tag);
    let _ = fs::remove_dir_all(&dest);
    fs::create_dir_all(&dest).unwrap();
    let options = ExtractOptions {
        keep_xattrs: true,
        ..ExtractOptions::new(&dest)
    };
    extract(archive, &options, &mut |_| {}, &never_cancel).unwrap();
    dest
}

#[test]
#[cfg(target_os = "macos")]
fn zip_round_trips_xattrs_and_hides_the_sidecar() {
    let dir = temp_dir("zip");
    let src = dir.join("src");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::write(src.join("a.txt"), b"plain content").unwrap();
    fs::write(src.join("nested/deep.txt"), b"deep content").unwrap();
    assert!(tag(&src.join("a.txt"), b"\x01\x02finder-tag"), "写属性失败");

    let archive = build(&dir, OutputFormat::Zip, "tags.zip", true);

    // 包里必须有 AppleDouble 记录，且落在 __MACOSX 下
    let reader = plico_formats::open(&archive).unwrap();
    let names: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("__MACOSX/") && n.ends_with("._a.txt")),
        "缺 AppleDouble 记录：{names:?}"
    );
    // 新建的文件在 APFS 上自带 com.apple.provenance，所以 sidecar 不能按
    // 「有 user.demo 才有」来判断——只要求它存在、且不污染解出来的目录。

    let dest = unzip(&dir, &archive, "out");
    assert!(
        !dest.join("__MACOSX").exists(),
        "__MACOSX 不该当成目录解出来"
    );
    assert_eq!(
        fs::read(dest.join("src/a.txt")).unwrap(),
        b"plain content".to_vec(),
        "文件内容被 sidecar 影响了"
    );
    assert_eq!(
        demo_value(&dest.join("src/a.txt")).as_deref(),
        Some(b"\x01\x02finder-tag".as_slice()),
        "属性没还原"
    );
    assert_eq!(demo_value(&dest.join("src/nested/deep.txt")), None);
}

#[test]
#[cfg(target_os = "macos")]
fn switching_the_knob_off_writes_no_metadata() {
    let dir = temp_dir("off");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"x").unwrap();
    assert!(tag(&src.join("a.txt"), b"v"));

    let archive = build(&dir, OutputFormat::Zip, "plain.zip", false);
    let reader = plico_formats::open(&archive).unwrap();
    let names: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(
        !names.iter().any(|n| n.contains("__MACOSX")),
        "关掉开关还在写元数据：{names:?}"
    );

    let dest = unzip(&dir, &archive, "out");
    assert_eq!(demo_value(&dest.join("src/a.txt")), None, "不该凭空多出属性");
}

#[test]
#[cfg(target_os = "macos")]
fn tar_round_trips_xattrs_through_pax() {
    let dir = temp_dir("tar");
    let src = dir.join("src");
    fs::create_dir_all(src.join("nested")).unwrap();
    fs::write(src.join("a.txt"), b"plain content").unwrap();
    fs::write(src.join("nested/deep.txt"), b"deep content").unwrap();
    assert!(tag(&src.join("a.txt"), b"tar-side"));

    let archive = build(&dir, OutputFormat::Tar, "tags.tar", true);
    let dest = unzip(&dir, &archive, "out");
    assert_eq!(
        demo_value(&dest.join("src/a.txt")).as_deref(),
        Some(b"tar-side".as_slice()),
        "pax 里的属性没读回来"
    );
}

#[test]
fn seven_zip_has_nowhere_to_put_xattrs() {
    // 7z 没有存放位置：开着开关也不该报错，内容照旧。
    let dir = temp_dir("7z");
    let archive = build(&dir, OutputFormat::SevenZ, "plain.7z", true);
    assert!(archive.exists());
    let dest = unzip(&dir, &archive, "out");
    assert_eq!(
        fs::read(dest.join("src/a.txt")).unwrap(),
        b"plain content".to_vec()
    );
}
/// 最硬的一条：让 macOS 自己的 `ditto` 解我们的 zip，看属性有没有被它认出来。
///
/// 只在我们自己解析器里往返成功说明不了兼容性——早先的 AppleDouble 布局就是这样
/// 自洽却被 ditto 拒收（`._name` 被当成普通文件，报 `File exists`）。
#[test]
#[cfg(target_os = "macos")]
fn ditto_reads_our_sidecar() {
    let dir = temp_dir("ditto");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"plain content").unwrap();
    assert!(tag(&src.join("a.txt"), b"finder-tag"));

    let archive = build(&dir, OutputFormat::Zip, "tags.zip", true);
    let dest = dir.join("ditto-out");
    fs::create_dir_all(&dest).unwrap();
    let status = std::process::Command::new("ditto")
        .arg("-x")
        .arg("-k")
        .arg(&archive)
        .arg(&dest)
        .status();
    let Ok(status) = status else {
        eprintln!("跳过：没有 ditto");
        return;
    };
    assert!(status.success(), "ditto 解包失败（AppleDouble 不被认）");
    assert!(!dest.join("__MACOSX").exists(), "ditto 没把 sidecar 当元数据");
    assert_eq!(
        demo_value(&dest.join("src/a.txt")).as_deref(),
        Some(b"finder-tag".as_slice()),
        "ditto 没还原我们的属性"
    );
}

#[test]
#[cfg(target_os = "macos")]
fn encrypted_zip_leaves_the_metadata_tree_out() {
    // 加密包里一旦出现 `__MACOSX/._x`，libarchive（访达、ditto、bsdtar 同一个
    // 引擎）会报 "Unsupported ZIP compression method (aes)" 并把退出码变成 1；
    // 明文塞进去又会通过文件名泄露目录结构。所以加密时干脆不带元数据。
    let dir = temp_dir("enc");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.txt"), b"plain content").unwrap();
    assert!(tag(&src.join("a.txt"), b"v"), "写属性失败");

    let out = dir.join("enc.zip");
    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 1,
        exclude_mac: false,
        keep_xattrs: true,
        password: Some("pw".to_string()),
        ..CreateOptions::default()
    };
    create(&out, &[src], &options, &mut |_| {}, &never_cancel).unwrap();

    let reader = plico_formats::open(&out).unwrap();
    let names: Vec<String> = reader.entries().iter().map(|e| e.path.clone()).collect();
    assert!(
        !names.iter().any(|n| n.contains("__MACOSX")),
        "加密包不该带 __MACOSX：{names:?}"
    );

    let dest = dir.join("out");
    let extract_options = ExtractOptions {
        keep_xattrs: true,
        password: Some("pw".to_string()),
        ..ExtractOptions::new(&dest)
    };
    extract(&out, &extract_options, &mut |_| {}, &never_cancel).unwrap();
    assert_eq!(
        fs::read(dest.join("src/a.txt")).unwrap(),
        b"plain content".to_vec()
    );
}

#[test]
#[cfg(target_os = "macos")]
fn resource_fork_goes_into_the_id2_slot() {
    // 资源叉在 AppleDouble 里有专属的 id=2 记录，混进 ATTR 表里 macOS 认不出来。
    let dir = temp_dir("rsrc");
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    let file = src.join("doc.txt");
    fs::write(&file, b"data").unwrap();

    let fork: Vec<u8> = (0..2048u32).map(|i| (i % 251) as u8).collect();
    let mut attrs = xattr::read(&file);
    attrs.push(("com.apple.ResourceFork".to_string(), fork.clone()));
    let blob = xattr::build_apple_double(&attrs);

    // id=2 的偏移与长度必须指向真实的资源叉数据
    let be32 = |at: usize| u32::from_be_bytes([blob[at], blob[at + 1], blob[at + 2], blob[at + 3]]);
    assert_eq!(be32(26), 9, "第一条应该是 FinderInfo");
    assert_eq!(be32(38), 2, "第二条应该是资源叉");
    let offset = be32(42) as usize;
    let len = be32(46) as usize;
    assert_eq!(&blob[offset..offset + len], fork.as_slice(), "资源叉数据不对");

    let parsed = xattr::parse_apple_double(&blob);
    assert_eq!(
        parsed
            .iter()
            .find(|(name, _)| name == "com.apple.ResourceFork")
            .map(|(_, value)| value.clone()),
        Some(fork),
        "解析回来的资源叉不对"
    );
}
