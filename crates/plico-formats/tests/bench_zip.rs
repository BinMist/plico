//! zip 解压的基准测量（默认跳过，手动跑）。
//!
//! ```text
//! cargo test --release -p plico-formats --test bench_zip -- --ignored --nocapture
//! ```
//!
//! 语料放在 `/tmp/pbench/bench.zip`（约 600 MB 源、4 个大文本 + 2000 个小文件），
//! 数字进 `docs/dev-plan.md` 的性能表。只测解压，因为写入走 7zz 那条外部进程。

use std::path::PathBuf;
use std::time::Instant;

use plico_core::ExtractOptions;
use plico_formats::{extract, open_with_password};

fn cpu_ms() -> f64 {
    // RUSAGE_SELF：进程自身的 user + sys，能看出多线程有没有真的把 CPU 吃满
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            let user = usage.ru_utime.tv_sec as f64 * 1000.0 + usage.ru_utime.tv_usec as f64 / 1000.0;
            let sys = usage.ru_stime.tv_sec as f64 * 1000.0 + usage.ru_stime.tv_usec as f64 / 1000.0;
            user + sys
        } else {
            0.0
        }
    }
}

#[test]
#[ignore]
fn bench_zip_extract() {
    let archive = PathBuf::from("/tmp/pbench/bench.zip");
    if !archive.exists() {
        eprintln!("跳过：没有 /tmp/pbench/bench.zip");
        return;
    }
    let dest = PathBuf::from("/tmp/pbench/out");
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(&dest).unwrap();

    let reader = open_with_password(&archive, None).unwrap();
    let entries = reader.entries().len();
    let total: u64 = reader.entries().iter().map(|e| e.size).sum();
    drop(reader);

    let mut last = 0u64;
    let cpu0 = cpu_ms();
    let wall0 = Instant::now();
    let report = extract(
        &archive,
        &ExtractOptions::new(&dest),
        &mut |p| last = p.bytes_done,
        &|| false,
    )
    .unwrap();
    let wall = wall0.elapsed().as_secs_f64();
    let cpu = (cpu_ms() - cpu0) / 1000.0;

    println!(
        "entries={entries} total={:.1} MiB extracted={} files / {:.1} MiB",
        total as f64 / 1048576.0,
        report.files,
        report.bytes as f64 / 1048576.0,
    );
    println!(
        "wall={wall:.2}s cpu={cpu:.2}s parallelism={:.2}x throughput={:.1} MiB/s (last={last})",
        cpu / wall,
        report.bytes as f64 / 1048576.0 / wall
    );
    // 解出来再删掉，别把盘占着
    let _ = std::fs::remove_dir_all(&dest);
}
/// 分组测量：只解大文件 / 只解小文件，看时间花在哪。
#[test]
#[ignore]
fn bench_zip_split() {
    let archive = PathBuf::from("/tmp/pbench/bench.zip");
    if !archive.exists() {
        return;
    }
    for (tag, only) in [
        ("big", vec!["src/big".to_string()]),
        ("small", vec!["src/small".to_string()]),
    ] {
        let dest = PathBuf::from(format!("/tmp/pbench/out-{tag}"));
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        let mut opts = ExtractOptions::new(&dest);
        opts.only = Some(only);
        let cpu0 = cpu_ms();
        let t = Instant::now();
        let report = extract(&archive, &opts, &mut |_| {}, &|| false).unwrap();
        println!(
            "{tag}: wall={:.2}s cpu={:.2}s files={} {:.1} MiB",
            t.elapsed().as_secs_f64(),
            (cpu_ms() - cpu0) / 1000.0,
            report.files,
            report.bytes as f64 / 1048576.0
        );
        let _ = std::fs::remove_dir_all(&dest);
    }
}

/// 打包侧：我们的 zip writer 与 `7zz a -tzip -mmt=on` 各跑一遍。
#[test]
#[ignore]
fn bench_zip_create() {
    let src = PathBuf::from("/tmp/pbench/src");
    if !src.exists() {
        return;
    }
    let out = PathBuf::from("/tmp/pbench/ours.zip");
    let _ = std::fs::remove_file(&out);
    let cpu0 = cpu_ms();
    let t = Instant::now();
    let mut opts = plico_formats::CreateOptions::default();
    opts.format = plico_formats::OutputFormat::Zip;
    opts.level = 5;
    opts.exclude_mac = false;
    let report = plico_formats::create(&out, &[src.clone()], &opts, &mut |_| {}, &|| false).unwrap();
    println!(
        "ours: wall={:.2}s cpu={:.2}s {:.1} MiB → {:.1} MiB",
        t.elapsed().as_secs_f64(),
        (cpu_ms() - cpu0) / 1000.0,
        report.bytes as f64 / 1048576.0,
        std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0) as f64 / 1048576.0
    );
    let _ = std::fs::remove_file(&out);
}
