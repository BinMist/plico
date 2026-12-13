//! 「7zz 解到暂存目录，再按冲突策略搬进目标」这套共用流程。
//!
//! 为什么需要它：RAR 是 solid 的、7z 是 CPU 密集的，逐条起进程或逐条解都要
//! 反复重算同一段压缩流。交给 7zz 一次整包（或整批选中条目）解到暂存目录，
//! 多核一起上，然后由我们自己逐条搬——路径净化、冲突策略、断点续传记账都还
//! 留在 plico-core 这边，行为不变。
//!
//! 代价是解压期间目标盘上同时存在「暂存 + 已搬走的部分」，峰值约等于解压后
//! 的体积；换来的是速度与策略一致。7z 若确定不会撞名，调用方可以走直解，
//! 不经过这里。

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{
    sanitize_entry_path, write_entry_stream, ExtractOptions, ExtractReport, PlicoError, Progress,
    Result,
};

/// 暂存目录名。放在目标目录里，保证和目标同一块盘——搬运用 rename，不复制数据。
pub(crate) fn stage_dir(options: &ExtractOptions, tag: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    options.dest.join(format!(
        ".plico-{tag}-{}-{stamp}",
        std::process::id()
    ))
}

/// 让 7zz 把整包（或 `only` 指定的条目）解到 `stage`。
///
/// 进度取 7zz 的百分比折算成字节；取消时直接 kill，调用方负责清暂存目录。
pub(crate) fn stage_extract(
    cli: &Path,
    archive: &Path,
    stage: &Path,
    only: Option<&Vec<String>>,
    password: Option<&str>,
    bytes_total: u64,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let mut command = Command::new(cli);
    command
        .arg("x")
        .arg("-y")
        .arg(format!("-o{}", stage.to_string_lossy()))
        // 进度走 stdout，文件名统一按 UTF-8 解释
        .arg("-bsp1")
        .arg("-sccUTF-8");
    if let Some(secret) = password {
        // 7zz 不带值的 `-p` 只认终端输入，管道喂 stdin 会被当成空密码，
        // 所以只能把密码拼进参数。代价是密码在进程存活期间对 `ps` 可见，
        // 与 7-Zip 官方命令行一致；另外 stdin 仍留一条，兼容将来换回交互路径。
        command.arg(format!("-p{secret}"));
    }
    command.arg(archive);
    if let Some(paths) = only {
        command.arg("--").args(paths);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(PlicoError::Io)?;
    if let (Some(mut stdin), Some(secret)) = (child.stdin.take(), password) {
        // 加密头 + 数据要问两次密码；多写一行，多余的会被忽略
        let _ = writeln!(stdin, "{secret}");
        let _ = writeln!(stdin, "{secret}");
    }

    // stderr 一般只有报错，但绝不能让它把管道堵死——单开一条线程抽干
    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let mut cancelled = false;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line).map_err(PlicoError::Io)? == 0 {
                break;
            }
            if should_cancel() {
                let _ = child.kill();
                cancelled = true;
                break;
            }
            // 7zz 用 \r 刷新同一行，这里按 \n 读到的行里可能夹着多段
            for chunk in line.split(|b| *b == b'\r') {
                if let Some(pct) = parse_percent(chunk) {
                    on_progress(Progress {
                        files_done: 0,
                        files_total: 0,
                        bytes_done: pct.saturating_mul(bytes_total) / 100,
                        bytes_total,
                        current: String::new(),
                    });
                }
            }
        }
    }

    let status = child.wait().map_err(PlicoError::Io)?;
    let stderr_text = stderr_reader.join().unwrap_or_default();
    if cancelled || should_cancel() {
        return Err(PlicoError::Cancelled);
    }
    if !status.success() {
        let text = String::from_utf8_lossy(&stderr_text);
        let lowered = text.to_lowercase();
        if lowered.contains("wrong password") || lowered.contains("cannot open encrypted") {
            return Err(PlicoError::BadPassword);
        }
        return Err(PlicoError::Corrupt(format!(
            "7zz 解压失败：{}",
            text.lines().find(|l| !l.trim().is_empty()).unwrap_or("归档损坏")
        )));
    }
    Ok(())
}

/// 让 7zz 校验整包（`t`）。7z 的 CRC 校验同样吃 CPU，交给多线程的 7zz 比
/// 自己逐条读快；取消就 kill。
pub(crate) fn cli_verify(
    cli: &Path,
    archive: &Path,
    password: Option<&str>,
    should_cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let mut command = Command::new(cli);
    command.arg("t").arg("-y").arg("-sccUTF-8");
    if let Some(secret) = password {
        command.arg(format!("-p{secret}"));
    }
    command.arg(archive);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());

    let mut child = command.spawn().map_err(PlicoError::Io)?;
    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let mut cancelled = false;
    if let Some(stdout) = child.stdout.take() {
        let mut reader = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line).map_err(PlicoError::Io)? == 0 {
                break;
            }
            if should_cancel() {
                let _ = child.kill();
                cancelled = true;
                break;
            }
        }
    }

    let status = child.wait().map_err(PlicoError::Io)?;
    let stderr_text = stderr_reader.join().unwrap_or_default();
    if cancelled || should_cancel() {
        return Err(PlicoError::Cancelled);
    }
    if !status.success() {
        let text = String::from_utf8_lossy(&stderr_text);
        let lowered = text.to_lowercase();
        if lowered.contains("wrong password") || lowered.contains("cannot open encrypted") {
            return Err(PlicoError::BadPassword);
        }
        return Err(PlicoError::Corrupt(
            "7zz 校验失败：归档损坏".to_string(),
        ));
    }
    Ok(())
}

/// 把暂存目录按冲突策略搬进目标目录，顺手维护进度与续传记账。
pub(crate) fn merge_stage(
    stage: &Path,
    options: &ExtractOptions,
    report: &mut ExtractReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
    files_total: usize,
    bytes_total: u64,
) -> Result<()> {
    let mut stack = vec![stage.to_path_buf()];
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    while let Some(dir) = stack.pop() {
        for item in std::fs::read_dir(&dir)? {
            let item = item?;
            let path = item.path();
            if item.file_type()?.is_dir() {
                dirs.push(path.clone());
                stack.push(path);
            } else {
                files.push(path);
            }
        }
    }
    // 目录先建，空目录才不会丢
    for dir in &dirs {
        let rel = relative(stage, dir);
        match options.target(&rel) {
            Ok(Some(target)) => {
                let _ = std::fs::create_dir_all(&target);
            }
            Ok(None) => {}
            Err(_) => report.unsafe_entries += 1,
        }
    }

    for path in files {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        let rel = relative(stage, &path);
        if sanitize_entry_path(&rel).is_err() {
            report.unsafe_entries += 1;
            continue;
        }
        if !options.accepts(&rel) {
            continue;
        }
        // 断点续传：上次已经落盘的条目不再搬一次
        if options.is_done(&rel) {
            report.skipped += 1;
            continue;
        }
        let target = match options.target(&rel) {
            Ok(Some(target)) => target,
            Ok(None) => {
                report.skipped += 1;
                continue;
            }
            Err(_) => {
                report.unsafe_entries += 1;
                continue;
            }
        };
        let mut input = std::fs::File::open(&path)?;
        let size = input.metadata().map(|m| m.len()).unwrap_or(0);
        let name = rel.clone();
        write_entry_stream(
            &target,
            &mut input,
            size,
            &mut |chunk| {
                report.bytes += chunk;
                on_progress(Progress {
                    files_done: report.files,
                    files_total,
                    bytes_done: report.bytes,
                    bytes_total,
                    current: name.clone(),
                });
            },
            should_cancel,
        )?;
        report.files += 1;
        options.mark_done(&name);
    }
    Ok(())
}

/// 相对暂存目录的路径，统一用 `/` 分隔（归档内路径都是这种写法）。
pub(crate) fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// `  12%` 这种进度片段，取前面的数字；其它行（文件名、汇总）返回 None。
pub(crate) fn parse_percent(line: &[u8]) -> Option<u64> {
    let text = String::from_utf8_lossy(line);
    let trimmed = text.trim_start();
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !trimmed[digits.len()..].starts_with('%') {
        return None;
    }
    digits.parse().ok()
}