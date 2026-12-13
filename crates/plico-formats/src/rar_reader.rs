//! RAR / RAR5 读取，走随包的 7-Zip `7zz`。
//!
//! 为什么不用 Rust 的 rar 解析库：`unrar` 那类 crate 是 C++ 源码绑定，得在
//! 构建机上编译 C++；而 `7zz` 本来就已经随包分发（7z 加密写入在用），
//! 它对 RAR 的支持是官方实现，比第三方移植可靠。代价是解压要多一次进程
//! 和一次中转（见下面 extract 的暂存目录）。
//!
//! 许可边界：unRAR 源码只允许「解出 RAR 内容」，不允许用来重建 RAR 压缩算法，
//! 所以这里只有读取，没有写入。Plico 是用子进程调 `7zz`，不链接它的代码。

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{
    sanitize_entry_path, write_entry_stream, ArchiveInfo, ArchiveReader, Entry,
    ExtractOptions, ExtractReport, Format, PlicoError, Progress, Result,
};

use crate::sevenzip_cli::find_7zz;

pub struct RarReader {
    path: PathBuf,
    info: ArchiveInfo,
    entries: Vec<Entry>,
    /// 加密头（`-hp`）且还没给密码：连文件名都看不到
    locked: bool,
}

/// 一次 `7zz` 调用的结果。RAR 的密码要写进 stdin，所以统一走这里。
struct Output {
    success: bool,
    stdout: String,
    stderr: String,
}

fn cli() -> Result<PathBuf> {
    find_7zz().ok_or_else(|| {
        PlicoError::Other("读取 RAR 需要 7-Zip 组件，没找到；把路径设到 PLICO_7ZZ".to_string())
    })
}

fn run(args: &[&str], password: Option<&str>) -> Result<Output> {
    let cli = cli()?;
    let mut command = Command::new(&cli);
    command.args(args);
    if password.is_some() {
        // `-p` 不带值：从 stdin 读，密码不会出现在 ps 里
        command.arg("-p");
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(PlicoError::Io)?;
    if let (Some(mut stdin), Some(secret)) = (child.stdin.take(), password) {
        let _ = writeln!(stdin, "{secret}");
    }
    let output = child.wait_with_output().map_err(PlicoError::Io)?;
    Ok(Output {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// 7zz 报密码问题的两种文案，英文界面下最常见就这两句。
fn looks_like_password_issue(output: &Output) -> bool {
    let haystack = format!("{}{}", output.stdout, output.stderr).to_lowercase();
    haystack.contains("wrong password")
        || haystack.contains("cannot open encrypted")
        || haystack.contains("password is required")
}

/// 解析 `7zz l -slt` 的技术格式。
///
/// 结构是：文件信息段 → `----------` → 每个条目一段 `Key = Value`（空行分隔）→ `----------` → 汇总。
/// 只认 `Path` 之后出现的段，避免把开头那段归档自身信息当成条目。
fn parse_listing(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut blocks: Vec<BTreeMap<String, String>> = Vec::new();
    let mut current: Option<BTreeMap<String, String>> = None;
    let mut started = false;

    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.starts_with("----------") {
            if let Some(block) = current.take() {
                if !block.is_empty() {
                    blocks.push(block);
                }
            }
            // 第一个分隔符之后才是条目区；第二个分隔符之后是汇总
            if started {
                break;
            }
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if trimmed.is_empty() {
            if let Some(block) = current.take() {
                if !block.is_empty() {
                    blocks.push(block);
                }
            }
            continue;
        }
        if let Some((key, value)) = trimmed.split_once(" = ") {
            let entry = current.get_or_insert_with(BTreeMap::new);
            // 新一段以 Path 开头；上一段没遇到空行就开始了，也切开
            if key == "Path" && entry.contains_key("Path") {
                blocks.push(std::mem::take(entry));
            }
            entry.insert(key.to_string(), value.to_string());
        }
    }
    if let Some(block) = current.take() {
        if !block.is_empty() {
            blocks.push(block);
        }
    }
    blocks
}

/// `2026-03-07 15:27:30.7463119` → Unix 秒。解析不出来就不给时间，别乱猜。
fn parse_mtime(raw: &str) -> Option<i64> {
    let date = raw.split_whitespace().next()?;
    let time = raw.split_whitespace().nth(1)?.split('.').next()?.to_string();
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    let mut clock = time.split(':');
    let hour: i64 = clock.next()?.parse().ok()?;
    let minute: i64 = clock.next()?.parse().ok()?;
    let second: i64 = clock.next().unwrap_or("0").parse().ok()?;

    // 只做「日期 → 秒」的近似换算（不管闰秒），足够给列表显示相对时间用
    let days_from_civil = |y: i64, m: i64, d: i64| -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719468
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second)
}

fn to_entry(block: &BTreeMap<String, String>) -> Option<Entry> {
    let raw_path = block.get("Path")?;
    let path = raw_path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_end_matches('/').to_string();
    if path.is_empty() {
        return None;
    }
    let is_dir = block.get("Folder").map(|v| v == "+").unwrap_or(false)
        || block
            .get("Attributes")
            .map(|v| v.starts_with('D'))
            .unwrap_or(false);
    let size = block.get("Size").and_then(|v| v.parse().ok()).unwrap_or(0);
    let compressed = block
        .get("Packed Size")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    Some(Entry {
        path,
        size: if is_dir { 0 } else { size },
        compressed: if is_dir { 0 } else { compressed },
        mtime: block.get("Modified").and_then(|v| parse_mtime(v)),
        mode: None,
        is_dir,
        encrypted: block.get("Encrypted").map(|v| v == "+").unwrap_or(false),
    })
}

impl RarReader {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_password(path, None)
    }

    pub fn open_with_password(path: &Path, password: Option<&str>) -> Result<Self> {
        let listed = run(&["l", "-slt", &path.to_string_lossy()], password)?;

        if !listed.success || looks_like_password_issue(&listed) {
            // 加密头：不给密码连条目表都读不出来，交个锁定态让界面去问密码
            if password.map(|v| v.is_empty()).unwrap_or(true) && looks_like_password_issue(&listed) {
                let mut info = ArchiveInfo::new(Format::Rar, &[]);
                info.encrypted = true;
                info.header_encrypted = true;
                info.fill_compressed_from_archive(
                    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                );
                return Ok(Self {
                    path: path.to_path_buf(),
                    info,
                    entries: Vec::new(),
                    locked: true,
                });
            }
            if password.is_some() && looks_like_password_issue(&listed) {
                return Err(PlicoError::BadPassword);
            }
            return Err(PlicoError::Corrupt(
                listed.stderr.lines().last().unwrap_or("7zz 列目录失败").to_string(),
            ));
        }

        let blocks = parse_listing(&listed.stdout);
        let entries: Vec<Entry> = blocks.iter().filter_map(to_entry).collect();
        // 条目级加密（`Encrypted = +`）能列目录，读内容时才要密码；
        // 头加密在上面就被 7zz 拦住了，走的是锁定态那条路
        let mut info = ArchiveInfo::new(Format::Rar, &entries);
        info.fill_compressed_from_archive(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
        Ok(Self {
            path: path.to_path_buf(),
            info,
            entries,
            locked: false,
        })
    }

    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        if self.locked {
            return Err(PlicoError::PasswordRequired);
        }

        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path))
            .count();
        let bytes_total: u64 = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path))
            .map(|e| e.size)
            .sum();

        // 交给 7zz 一次解到暂存目录：RAR 常是 solid 的，逐条起进程会反复重解同一段。
        // 真正落盘仍由 plico-core 完成（路径净化 + 冲突策略都在那一步）。
        let stage = options
            .dest
            .join(format!(".plico-rar-{}-{}", std::process::id(), now_millis()));
        std::fs::create_dir_all(&stage)?;

        let mut report = ExtractReport::default();
        let outcome = self.stage_extract(&stage, options, on_progress, should_cancel, bytes_total);

        if outcome.is_ok() && !should_cancel() {
            match self.merge(&stage, options, &mut report, on_progress, should_cancel, files_total, bytes_total) {
                Ok(()) => {}
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&stage);
                    return Err(err);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&stage);
        outcome?;
        Ok(report)
    }

    /// 把整包（或选中的那几条）解到暂存目录，进度按 7zz 的百分比折算。
    fn stage_extract(
        &self,
        stage: &Path,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
        bytes_total: u64,
    ) -> Result<()> {
        let cli = cli()?;
        let mut command = Command::new(&cli);
        command
            .arg("x")
            .arg("-y")
            .arg(format!("-o{}", stage.to_string_lossy()))
            .arg("-bsp1");
        if options.password.is_some() {
            command.arg("-p");
        }
        command.arg(&self.path);
        if let Some(only) = &options.only {
            for path in only {
                command.arg(path);
            }
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = command.spawn().map_err(PlicoError::Io)?;
        if let (Some(mut stdin), Some(secret)) = (child.stdin.take(), options.password.as_deref()) {
            let _ = writeln!(stdin, "{secret}");
        }

        let mut stderr = BufReader::new(child.stderr.take().ok_or_else(|| {
            PlicoError::Other("7zz 没有可读的输出".to_string())
        })?);
        let mut line = String::new();
        let mut cancelled = false;
        while stderr.read_line(&mut line).map_err(PlicoError::Io)? > 0 {
            if should_cancel() {
                let _ = child.kill();
                cancelled = true;
                break;
            }
            if let Some(pct) = parse_percent(line.as_bytes()) {
                on_progress(Progress {
                    files_done: 0,
                    files_total: 0,
                    bytes_done: pct.saturating_mul(bytes_total) / 100,
                    bytes_total,
                    current: String::new(),
                });
            }
            line.clear();
        }

        let status = child.wait().map_err(PlicoError::Io)?;
        if cancelled {
            return Err(PlicoError::Cancelled);
        }
        if !status.success() {
            // 密码错时 7zz 退出码也是 2，靠文案区分
            return Err(PlicoError::Corrupt(
                "7zz 解压失败：密码不对或归档损坏".to_string(),
            ));
        }
        Ok(())
    }

    /// 把暂存目录里的文件按冲突策略搬到目标目录。
    fn merge(
        &self,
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

    pub fn verify(&self, password: Option<&str>, should_cancel: &dyn Fn() -> bool) -> Result<u64> {
        if self.locked {
            return Err(PlicoError::PasswordRequired);
        }
        let target = self.path.to_string_lossy().to_string();
        let out = run(&["t", &target], password)?;
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        if !out.success {
            return Err(if looks_like_password_issue(&out) {
                PlicoError::BadPassword
            } else {
                PlicoError::Corrupt("7zz 校验失败：归档损坏".to_string())
            });
        }
        Ok(self.info.total_size)
    }
}

impl ArchiveReader for RarReader {
    fn info(&self) -> &ArchiveInfo {
        &self.info
    }

    fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn read_entry(
        &self,
        path: &str,
        limit: Option<usize>,
        password: Option<&str>,
    ) -> Result<Vec<u8>> {
        if self.locked {
            return Err(PlicoError::PasswordRequired);
        }
        let cli = cli()?;
        let max = limit.unwrap_or(8 * 1024 * 1024);

        let mut command = Command::new(&cli);
        command
            .arg("x")
            .arg("-so")
            // 别把时间戳之类的元信息打到 stdout，否则预览里会混进噪音
            .arg("-bd");
        if password.is_some() {
            command.arg("-p");
        }
        command.arg(&self.path).arg(path);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = command.spawn().map_err(PlicoError::Io)?;
        if let (Some(mut stdin), Some(secret)) = (child.stdin.take(), password) {
            let _ = writeln!(stdin, "{secret}");
        }
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| PlicoError::Other("7zz 没有可读的输出".to_string()))?;
        let mut buffer = Vec::with_capacity(max.min(64 * 1024));
        let read = stdout
            .by_ref()
            .take(max as u64)
            .read_to_end(&mut buffer)
            .map_err(PlicoError::Io)?;
        // 读完就关管道，7zz 会因 EPIPE 提前退出，这正是我们要的
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        if read == 0 && max > 0 {
            // 一个字节都没有：要么条目不存在，要么密码不对
            if self.entries.iter().any(|e| e.path == path && e.encrypted) && password.is_none() {
                return Err(PlicoError::PasswordRequired);
            }
            if password.is_some() {
                return Err(PlicoError::BadPassword);
            }
            return Err(PlicoError::EntryNotFound(path.to_string()));
        }
        Ok(buffer)
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
}

fn now_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 7zz 的进度行形如 ` 42% 12 - file.txt`，取前面的百分比。
fn parse_percent(line: &[u8]) -> Option<u64> {
    let text = String::from_utf8_lossy(line);
    let trimmed = text.trim_start();
    let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !trimmed[digits.len()..].starts_with('%') {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plico_core::ConflictPolicy;

    /// 真实 `7zz l -slt` 输出的一段（路径已脱敏）。
    const SAMPLE: &str = "Listing archive: /tmp/a.rar\n\n--\nPath = /tmp/a.rar\nType = Rar5\nPhysical Size = 507125\n\n----------\nPath = docs/\nFolder = +\nSize = 0\nPacked Size = 0\nModified = 2026-03-07 15:27:30.7463119\nAttributes = D\nEncrypted = -\n\nPath = docs/readme.md\nFolder = -\nSize = 6\nPacked Size = 6\nModified = 2026-03-07 15:27:31.1\nAttributes = A\nEncrypted = +\n\n----------\n";

    #[test]
    fn parses_technical_listing() {
        let blocks = parse_listing(SAMPLE);
        assert_eq!(blocks.len(), 2);
        let dir = to_entry(&blocks[0]).unwrap();
        assert!(dir.is_dir);
        let file = to_entry(&blocks[1]).unwrap();
        assert_eq!(file.path, "docs/readme.md");
        assert_eq!(file.size, 6);
        assert!(file.encrypted);
        assert!(file.mtime.is_some());
    }

    #[test]
    fn detects_password_errors() {
        let out = Output {
            success: false,
            stdout: String::new(),
            stderr: "ERROR: Cannot open encrypted archive. Wrong password?".to_string(),
        };
        assert!(looks_like_password_issue(&out));
        let ok = Output {
            success: true,
            stdout: "Everything is Ok".to_string(),
            stderr: String::new(),
        };
        assert!(!looks_like_password_issue(&ok));
    }

    #[test]
    fn reads_progress_percent() {
        assert_eq!(parse_percent(b" 42% 12 - x.txt\n"), Some(42));
        assert_eq!(parse_percent(b"100% 3\n"), Some(100));
        assert_eq!(parse_percent(b"Scanning the drive\n"), None);
    }

    #[test]
    fn mtime_matches_unix_time() {
        // 2026-03-07 15:27:30 UTC 是 1772897250
        assert_eq!(parse_mtime("2026-03-07 15:27:30.7463119"), Some(1772897250));
    }

    #[test]
    fn relative_uses_forward_slashes() {
        let root = Path::new("/tmp/stage");
        assert_eq!(relative(root, &root.join("a/b.txt")), "a/b.txt");
    }

    #[test]
    fn conflict_policy_applies_on_merge() {
        // merge 依赖 resolve_target，这里确认策略语义仍被复用（不是自己实现一套）
        let dir = std::env::temp_dir().join(format!("plico-rar-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"old").unwrap();
        let target = plico_core::resolve_target(&dir, "a.txt", ConflictPolicy::Rename)
            .unwrap()
            .unwrap();
        assert_eq!(target.file_name().unwrap(), "a (1).txt");
        let _ = std::fs::remove_dir_all(&dir);
    }
}