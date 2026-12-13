//! 断点续传：半途取消之后，带 skip 集合再跑一遍，应当只补没写完的条目。

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use plico_core::{ConflictPolicy, ExtractOptions};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("plico-resume-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// 跑一趟完整解压，把「解了哪些条目」记下来——账本里就是这么记的。
fn record_done(path: &PathBuf, dest: &PathBuf) -> (HashSet<String>, Vec<String>) {
    let done = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = done.clone();
    let mut options = ExtractOptions::new(dest);
    options.conflict = ConflictPolicy::Overwrite;
    options.on_entry_done = Some(Arc::new(move |name: &str| {
        sink.lock().unwrap().push(name.to_string());
    }));

    // 取消时机没法从外部精确卡在条目之间，所以这里整包解一遍拿全量账本，
    // 再把其中一半"当作"上次没做完的——续传真正要验的就是
    // 「skip 集合里的不重写、其余补上」这条语义。
    let report = plico_formats::extract(path, &options, &mut |_| {}, &|| false).unwrap();
    assert!(report.files > 0);
    let names = done.lock().unwrap().clone();
    let half: HashSet<String> = names.iter().take(names.len() / 2).cloned().collect();
    (half, names)
}

#[test]
fn resume_skips_finished_entries_and_completes_the_rest() {
    let src = fixture("sample.zip");
    let dest = temp_dir("zip");

    // 第一趟拿到全部条目名，取前一半当作"已经写完"
    let (half, all) = record_done(&src, &dest);
    assert!(half.len() < all.len(), "样本条目太少，续传测不出来");

    // 把那一半留下的文件删掉，模拟"上次写完的文件被人挪走了"——
    // 续传不该依赖磁盘上的文件，只认账本
    for name in &half {
        let target = dest.join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
        let _ = fs::remove_file(target);
    }

    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Overwrite;
    options.skip_entries = Some(Arc::new(half.clone()));
    let report = plico_formats::extract(&src, &options, &mut |_| {}, &|| false).unwrap();

    assert_eq!(
        report.files + report.skipped,
        all.len(),
        "续传这一趟应当把「跳过的」和「补写的」加满整包"
    );
    assert!(report.skipped >= half.len(), "账本里的条目必须被跳过");

    // 被跳过的那一半文件确实没被重写
    for name in &half {
        let target = dest.join(name.replace('/', std::path::MAIN_SEPARATOR_STR));
        assert!(!target.exists(), "已经记过账的条目不该再写一次：{name}");
    }
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn skip_set_is_idempotent_when_complete() {
    let src = fixture("sample.zip");
    let dest = temp_dir("complete");

    let (_, all) = record_done(&src, &dest);
    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Overwrite;
    options.skip_entries = Some(Arc::new(all.iter().cloned().collect::<HashSet<_>>()));

    let report = plico_formats::extract(&src, &options, &mut |_| {}, &|| false).unwrap();
    assert_eq!(report.files, 0, "全都记过账了，这一趟不该再写任何条目");
    let _ = fs::remove_dir_all(&dest);
}