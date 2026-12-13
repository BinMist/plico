//! 「交给 `7zz` 列目录、再按需读条目」这套共用件。
//!
//! RAR 与 ISO 都没有可用的纯 Rust 读取器：7-Zip 对这两者的支持是官方实现，
//! 而它本来就随包分发（7z 写入在用），所以直接借它的 `l -slt` 输出，
//! 自己只负责把结果翻译成 [`Entry`]。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use plico_core::{Entry, PlicoError, Result};

use crate::sevenzip_cli::find_7zz;

/// 一次 `7zz` 调用的结果。
pub(crate) struct Output {
    pub(crate) success: bool,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) fn cli() -> Result<PathBuf> {
    find_7zz().ok_or_else(|| {
        PlicoError::Other("读取这个格式需要 7-Zip 组件，没找到；把路径设到 PLICO_7ZZ".to_string())
    })
}

pub(crate) fn run(args: &[&str], password: Option<&str>) -> Result<Output> {
    let cli = cli()?;
    let mut command = Command::new(&cli);
    command.args(args);
    if let Some(secret) = password {
        // 7zz 不带值的 `-p` 只认终端，管道喂 stdin 会被当成空密码（exit 2），
        // 所以只能拼进参数；代价是密码对 `ps` 可见，与 7-Zip 官方命令行一致
        command.arg(format!("-p{secret}"));
    }
    let output = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(PlicoError::Io)?;
    Ok(Output {
        success: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

/// 7zz 报密码问题的两种文案，英文界面下最常见就这两句。
pub(crate) fn looks_like_password_issue(output: &Output) -> bool {
    let haystack = format!("{}{}", output.stdout, output.stderr).to_lowercase();
    haystack.contains("wrong password")
        || haystack.contains("cannot open encrypted")
        || haystack.contains("password is required")
        // 加密头的包：`7zz` 会去读终端，我们把 stdin 设成 null，它拿到 EOF 就报
        // “Break signaled” 收场。内容是密码问题，但文案对不上，只能单认这一句。
        || haystack.contains("break signaled")
}

/// 解析 `7zz l -slt` 的技术格式。
///
/// 结构是：文件信息段 → `----------` → 每个条目一段 `Key = Value`（空行分隔）→ `----------` → 汇总。
/// 只认 `Path` 之后出现的段，避免把开头那段归档自身信息当成条目。
pub(crate) fn parse_listing(text: &str) -> Vec<BTreeMap<String, String>> {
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
pub(crate) fn parse_mtime(raw: &str) -> Option<i64> {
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

pub(crate) fn to_entry(block: &BTreeMap<String, String>) -> Option<Entry> {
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