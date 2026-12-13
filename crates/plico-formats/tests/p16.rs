//! 7z 解压改走 7zz 之后的行为回归。
//!
//! 关心四件事：内容与元数据对不对、撞名仍按策略处理、只解指定条目、密码错被识别。

use std::fs;
use std::path::{Path, PathBuf};

use plico_core::{ConflictPolicy, ExtractOptions};
use plico_formats::{create, CreateOptions, OutputFormat};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-p16-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sample(root: &Path) -> PathBuf {
    let src = root.join("docs");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), b"hello plico\n").unwrap();
    fs::write(src.join("sub/b.txt"), b"second file\n").unwrap();
    fs::create_dir_all(src.join("empty")).unwrap();
    src
}

fn make_7z(root: &Path, src: &Path, name: &str) -> PathBuf {
    let archive = root.join(name);
    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        ..CreateOptions::default()
    };
    let mut progress = |_p| {};
    create(&archive, &[src.to_path_buf()], &options, &mut progress, &|| false).unwrap();
    archive
}

fn has_7zz() -> bool {
    plico_formats::find_7zz().is_some()
}

/// 全新目标目录：走「直解到目标」那条快路，内容、目录层级、空目录都要在。
#[test]
fn direct_extract_writes_everything() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("direct");
    let src = sample(&dir);
    let archive = make_7z(&dir, &src, "docs.7z");
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();

    let options = ExtractOptions::new(&dest);
    let report = plico_formats::extract(&archive, &options, &mut |_| {}, &|| false).unwrap();

    assert_eq!(report.files, 2, "两个文件");
    assert!(report.unsafe_entries == 0);
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
    assert_eq!(fs::read(dest.join("docs/sub/b.txt")).unwrap(), b"second file\n");
    assert!(dest.join("docs/empty").is_dir(), "空目录不能丢");
}

/// 目标里已经有同名根目录、策略是「保留两者」：必须改名落盘，原目录一个字节不动。
#[test]
fn conflict_keeps_both() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("rename");
    let src = sample(&dir);
    let archive = make_7z(&dir, &src, "docs.7z");
    let dest = dir.join("out");
    fs::create_dir_all(dest.join("docs")).unwrap();
    fs::write(dest.join("docs/a.txt"), b"OLDER\n").unwrap();

    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Rename;
    // extract 内部会调 plan_root，把根目录改到「docs (1)」
    let report = plico_formats::extract(&archive, &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 2);

    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"OLDER\n", "老文件不能被覆盖");
    assert_eq!(
        fs::read(dest.join("docs (1)/a.txt")).unwrap(),
        b"hello plico\n",
        "新内容应落到改名后的目录"
    );
}

/// 只解指定条目：其余条目不该出现。
#[test]
fn only_selected_entry() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("only");
    let src = sample(&dir);
    let archive = make_7z(&dir, &src, "docs.7z");
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();

    let mut options = ExtractOptions::new(&dest);
    options.only = Some(vec!["docs/a.txt".to_string()]);
    plico_formats::extract(&archive, &options, &mut |_| {}, &|| false).unwrap();

    assert!(dest.join("docs/a.txt").exists());
    assert!(!dest.join("docs/sub/b.txt").exists(), "没选中的条目不该解出来");
}

/// 加密 7z：密码对能解，密码错要报「密码不对」而不是「归档损坏」。
#[test]
fn encrypted_7z_password_handling() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("enc");
    let src = sample(&dir);
    let archive = dir.join("secret.7z");
    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        password: Some("pli-co".to_string()),
        header_encryption: true,
        ..CreateOptions::default()
    };
    let mut progress = |_p| {};
    create(&archive, &[src], &options, &mut progress, &|| false).unwrap();

    let good = dir.join("good");
    fs::create_dir_all(&good).unwrap();
    let mut ok = ExtractOptions::new(&good);
    ok.password = Some("pli-co".to_string());
    plico_formats::extract(&archive, &ok, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(good.join("docs/a.txt")).unwrap(), b"hello plico\n");

    let bad = dir.join("bad");
    fs::create_dir_all(&bad).unwrap();
    let mut wrong = ExtractOptions::new(&bad);
    wrong.password = Some("nope".to_string());
    let err = plico_formats::extract(&archive, &wrong, &mut |_| {}, &|| false).unwrap_err();
    let text = format!("{err}");
    assert!(
        text.contains("密码") || text.contains("password"),
        "密码错要提示密码问题，实际：{text}"
    );
}
/// 续传：给一批「已完成」的条目，7z 走暂存再搬的那条路也要照账本跳过。
#[test]
fn resume_skips_finished_entries_7z() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    use std::sync::{Arc, Mutex};
    let dir = temp_dir("resume");
    let src = sample(&dir);
    let archive = make_7z(&dir, &src, "docs.7z");
    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();

    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = seen.clone();
    let mut first = ExtractOptions::new(&dest);
    first.on_entry_done = Some(Arc::new(move |name: &str| {
        sink.lock().unwrap().push(name.to_string());
    }));
    plico_formats::extract(&archive, &first, &mut |_| {}, &|| false).unwrap();
    let all = seen.lock().unwrap().clone();
    assert!(all.len() >= 2, "条目太少，续传测不出来");

    // 把其中一个写好之后又"丢了"，续传不该管它——只认账本
    fs::remove_file(dest.join("docs/a.txt")).unwrap();

    let skip: std::collections::HashSet<String> = all.iter().cloned().collect();
    fs::remove_file(dest.join("docs/sub/b.txt")).unwrap();
    let mut second = ExtractOptions::new(&dest);
    second.skip_entries = Some(Arc::new(skip));
    let report = plico_formats::extract(&archive, &second, &mut |_| {}, &|| false).unwrap();

    assert_eq!(report.files, 0, "全在账本里，不该再写任何文件");
    assert_eq!(report.skipped, 2);
    assert!(!dest.join("docs/sub/b.txt").exists(), "被跳过的条目不该补写");
}

/// 7z 分卷：产物是 xxx.7z.001，解压要认得出这是同一份包。
#[test]
fn split_7z_extracts() {
    if !has_7zz() {
        eprintln!("跳过：本机没有 7zz");
        return;
    }
    let dir = temp_dir("split");
    let src = sample(&dir);
    let archive = dir.join("docs.7z");
    let options = CreateOptions {
        format: OutputFormat::SevenZ,
        split: Some(256 * 1024),
        ..CreateOptions::default()
    };
    let mut progress = |_p| {};
    create(&archive, &[src], &options, &mut progress, &|| false).unwrap();
    assert!(dir.join("docs.7z.001").exists(), "应当产出分卷");

    let dest = dir.join("out");
    fs::create_dir_all(&dest).unwrap();
    let params = ExtractOptions::new(&dest);
    plico_formats::extract(&dir.join("docs.7z.001"), &params, &mut |_| {}, &|| false).unwrap();
    assert_eq!(fs::read(dest.join("docs/a.txt")).unwrap(), b"hello plico\n");
}
