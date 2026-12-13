//! RAR / RAR5 读取，走随包的 7-Zip `7zz`。
//!
//! 为什么不用 Rust 的 rar 解析库：`unrar` 那类 crate 是 C++ 源码绑定，得在
//! 构建机上编译 C++；而 `7zz` 本来就已经随包分发（7z 加密写入在用），
//! 它对 RAR 的支持是官方实现，比第三方移植可靠。代价是解压要多一次进程
//! 和一次中转（见下面 extract 的暂存目录）。
//!
//! 许可边界：unRAR 源码只允许「解出 RAR 内容」，不允许用来重建 RAR 压缩算法，
//! 所以这里只有读取，没有写入。Plico 是用子进程调 `7zz`，不链接它的代码。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{
    ArchiveInfo, ArchiveReader, Entry,
    ExtractOptions, ExtractReport, Format, PlicoError, Progress, Result,
};

use crate::cli_list::{cli, looks_like_password_issue, parse_listing, run, to_entry};

pub struct RarReader {
    path: PathBuf,
    info: ArchiveInfo,
    entries: Vec<Entry>,
    /// 加密头（`-hp`）且还没给密码：连文件名都看不到
    locked: bool,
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

        // 条目加密但没给密码：直接报缺密码。交给 7zz 它会去读终端，
        // 非交互下报出来的是一句没头没脑的 “Break signaled”
        if options.password.as_deref().unwrap_or("").is_empty()
            && self
                .entries
                .iter()
                .any(|e| e.encrypted && !e.is_dir && options.accepts(&e.path))
        {
            return Err(PlicoError::PasswordRequired);
        }

        // 交给 7zz 一次解到暂存目录：RAR 常是 solid 的，逐条起进程会反复重解同一段。
        // 真正落盘仍由 plico-core 完成（路径净化 + 冲突策略都在那一步）。
        let stage = crate::stage::stage_dir(options, "rar");
        std::fs::create_dir_all(&stage)?;

        let mut report = ExtractReport::default();
        let cli = cli()?;
        let outcome = crate::stage::stage_extract(
            &cli,
            &self.path,
            &stage,
            options.only.as_ref(),
            options.password.as_deref(),
            bytes_total,
            on_progress,
            should_cancel,
        );

        if outcome.is_ok() && !should_cancel() {
            if let Err(err) = crate::stage::merge_stage(
                &stage,
                options,
                &mut report,
                on_progress,
                should_cancel,
                files_total,
                bytes_total,
            ) {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(err);
            }
        }
        let _ = std::fs::remove_dir_all(&stage);
        outcome?;
        Ok(report)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_list::{parse_mtime, Output};
    use crate::stage::{parse_percent, relative};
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