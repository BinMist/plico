//! 7z 写入优先走外部 7zz（多核 LZMA2 + BCJ 过滤器），内置 writer 只当兜底。
//!
//! 从 P25 起 **默认就走 7zz**：`sevenz-rust` 0.6.1 是单线程、只支持 LZMA2、
//! 没有 BCJ，同一份物料比 7zz 慢一大截且压得更差。只有找不到 7zz 时才退回内置 writer。
//!
//! 早先只在这三种情况下走 7zz，现在仍然由它独家提供：
//! - **加密**：内置 writer 没有设密码的入口；
//! - **固实压缩**（`-ms=on`）：内置 writer 是逐条压缩的非固实包；
//! - **保留符号链接**（`-snl`）：内置 writer 只写普通文件。
//!
//! 读取不受影响：`sevenz-rust` 开了 `aes256` feature 就能解密（只能解 `-mhe=off` 的包，
//! 也就是加密内容但不加密文件名——这正是这里的写入口径）。
//!
//! 可执行文件按以下顺序查找：
//! 1. 环境变量 `PLICO_7ZZ`
//! 2. 与主程序同目录的 `7zz`（CLI 旁边）
//! 3. macOS bundle 的 `Contents/Resources/7zz`、`Contents/Resources/binaries/7zz`
//! 4. `PATH` 里的 `7zz` / `7z` / `7za`

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{PlicoError, Progress, Result};

use crate::create::{resolve_output_path, CreateOptions, CreateReport, SymlinkPolicy};

pub fn find_7zz() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PLICO_7ZZ") {
        let path = PathBuf::from(explicit);
        if is_executable(&path) {
            return Some(path);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                PathBuf::from("7zz"),
                PathBuf::from("../Resources/7zz"),
                PathBuf::from("../Resources/binaries/7zz"),
            ] {
                let candidate = dir.join(rel);
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in ["7zz", "7z", "7za"] {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
        && (fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false))
}

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// 用 7zz 写一个 7z（加密 / 固实 / 保留符号链接都走这里）。
///
/// 归档内路径与原 `create` 保持一致：单个源时以「源名」为根，放进归档；
/// 多个源时取公共父目录当工作目录，归档内保留相对路径。
pub fn write_with_7zz(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    let cli = find_7zz().ok_or_else(|| {
        PlicoError::Other(
            "这项 7z 写入需要 7-Zip 的 7zz，没找到；装好 7-Zip 或把路径设到 PLICO_7ZZ".to_string(),
        )
    })?;
    let password = options.password.as_deref().filter(|value| !value.is_empty());

    let (cwd, names) = work_dir_and_names(sources)?;
    let (files, bytes, skipped) = measure(sources, options.exclude_mac, &options.exclude)?;

    let archive = resolve_output_path(archive);
    // 7zz 是在 `current_dir(&cwd)` 里跑的，相对路径会被解析到源目录里——
    // 之前 CLI 传相对路径就会出现「报已创建、文件却在源目录」。这里统一换成绝对路径。
    let archive_abs = if archive.is_absolute() {
        archive.clone()
    } else {
        std::env::current_dir()?.join(&archive)
    };
    if let Some(parent) = archive_abs.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut command = Command::new(&cli);
    command
        .arg("a")
        .arg("-t7z")
        .arg(format!("-mx={}", options.level.min(9)))
        // 固实开关：内置 writer 只会写非固实包，所以关着也要显式标出来
        .arg(if options.solid { "-ms=on" } else { "-ms=off" });
    if options.symlinks == SymlinkPolicy::Store {
        command.arg("-snl");
    }
    // 线程数：给了才传，否则让 7zz 自己按核数决定
    if let Some(threads) = options.threads.filter(|n| *n > 0) {
        command.arg(format!("-mmt={threads}"));
    }
    // 自定义排除：`-xr!` 是递归匹配，子目录里同名文件也一起排除
    for pattern in &options.exclude {
        let pattern = pattern.trim();
        if !pattern.is_empty() {
            command.arg(format!("-xr!{pattern}"));
        }
    }
    // 内置 writer 会跳过 .DS_Store / ._* / __MACOSX，7zz 不主动跳，得显式排除，
    // 否则「默认跳过 Mac 元数据」这个偏好只在兜底路径生效
    if options.exclude_mac {
        for pattern in ["-xr!.DS_Store", "-xr!._*", "-xr!__MACOSX"] {
            command.arg(pattern);
        }
    }
    // 跳过符号链接：7zz 默认会「跟随」链接（-snl-），跟上就是把它指向的内容打进包，
    // 和「跳过」的语义相反。逐个按相对路径排除，链接指向的目录也就不会递归进去
    if options.symlinks == SymlinkPolicy::Skip {
        for link in collect_symlinks(&cwd, &names)? {
            command.arg(format!("-x!{link}"));
        }
    }
    if password.is_some() {
        // 头部加密是可选项：开了连文件名都要密码才能看
        command.arg(if options.header_encryption { "-mhe=on" } else { "-mhe=off" });
        // `-p` 不带值，让 7zz 从 stdin 读，避免密码出现在 ps 里
        command.arg("-p");
    }
    command.arg("-y").arg("-bsp1").arg(&archive_abs);
    for name in &names {
        command.arg(name);
    }
    command
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // stderr 不参与解析，接成 null 而不是 piped：管道没人读，7zz 写满缓冲会卡死
        .stderr(Stdio::null());

    let mut child = command.spawn().map_err(PlicoError::Io)?;
    if let (Some(mut stdin), Some(value)) = (child.stdin.take(), password) {
        let _ = writeln!(stdin, "{value}");
    }

    let mut stdout = child.stdout.take().ok_or_else(|| {
        PlicoError::Other("7zz 没有可读的输出".to_string())
    })?;

    let mut buffer = [0u8; 1024];
    let mut pending = Vec::new();
    let mut cancelled = false;
    loop {
        if should_cancel() {
            let _ = child.kill();
            cancelled = true;
            break;
        }
        let read = stdout.read(&mut buffer).map_err(PlicoError::Io)?;
        if read == 0 {
            break;
        }
        pending.extend_from_slice(&buffer[..read]);
        // 7zz 的进度用 \r 刷新，按 \r 和 \n 切出完整行
        while let Some(pos) = pending.iter().position(|byte| *byte == b'\r' || *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=pos).collect();
            if let Some((pct, current)) = parse_progress(&line) {
                on_progress(Progress {
                    files_done: pct as usize,
                    files_total: 100,
                    bytes_done: pct,
                    bytes_total: 100,
                    current,
                });
            }
        }
    }

    let status = child.wait().map_err(PlicoError::Io)?;

    if cancelled {
        let _ = fs::remove_file(&archive_abs);
        return Err(PlicoError::Cancelled);
    }
    if !status.success() {
        let _ = fs::remove_file(&archive_abs);
        return Err(PlicoError::Other(format!(
            "7zz 退出码 {}（密码为空、路径不可读或磁盘满了都会这样）",
            status.code().unwrap_or(-1)
        )));
    }

    if options.verify {
        let mut check = Command::new(&cli);
        check.arg("t");
        if password.is_some() {
            check.arg("-p");
        }
        let check = check
            .arg(&archive_abs)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut proc) = check {
            if let (Some(mut stdin), Some(value)) = (proc.stdin.take(), password) {
                let _ = writeln!(stdin, "{value}");
            }
            let ok = proc.wait().map(|s| s.success()).unwrap_or(false);
            if !ok {
                let _ = fs::remove_file(&archive_abs);
                return Err(PlicoError::Other("产物校验失败，已删除".to_string()));
            }
        }
    }

    let report = CreateReport {
        files,
        bytes,
        skipped,
        dest: archive.clone(),
        outputs: vec![archive.clone()],
        ..CreateReport::default()
    };

    // 删源交给 create() 的统一后处理：切分完才删，中途失败不会丢源
    Ok(report)
}

/// 进度行形如 `  5% 12 - name` 或 ` 45% 7 + dir/`，拆出百分数与当前路径。
///
/// `-` 后是正在写进去的名字（`+` 是正在扫描的名字）；名字可能被 7zz 自身截断成
/// `...`，也可能因为空格而带前后空白，这里统一裁掉。取不到名字就留空，
/// 界面上退回「只显示百分比」的老样子。
fn parse_progress(line: &[u8]) -> Option<(u64, String)> {
    let text = String::from_utf8_lossy(line);
    let trimmed = text.trim_start();
    let digits: String = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() || !trimmed.contains('%') {
        return None;
    }
    let pct = digits.parse::<u64>().ok()?;
    let current = trimmed
        .split_once(" - ")
        .or_else(|| trimmed.split_once(" + "))
        .map(|(_, name)| name.trim().to_string())
        .unwrap_or_default();
    Some((pct, current))
}

/// 决定 7zz 的工作目录和要传的参数名。
pub(crate) fn work_dir_and_names(sources: &[PathBuf]) -> Result<(PathBuf, Vec<String>)> {
    if sources.is_empty() {
        return Err(PlicoError::Other("没有要归档的文件".to_string()));
    }
    if sources.len() == 1 {
        let source = &sources[0];
        let name = source
            .file_name()
            .ok_or_else(|| PlicoError::Other(format!("路径没有文件名：{}", source.display())))?;
        let parent = source
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return Ok((parent, vec![name.to_string_lossy().to_string()]));
    }

    let root = common_root(sources);
    let mut names = Vec::new();
    for source in sources {
        let rel = source
            .strip_prefix(&root)
            .map_err(|_| PlicoError::Other(format!("算不出相对路径：{}", source.display())))?;
        names.push(rel.to_string_lossy().to_string());
    }
    Ok((root, names))
}

fn common_root(sources: &[PathBuf]) -> PathBuf {
    let mut root = sources[0]
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("/"));
    for source in &sources[1..] {
        while !source.starts_with(&root) {
            if !root.pop() {
                return PathBuf::from("/");
            }
        }
    }
    root
}

/// 列出要排除的符号链接（相对工作目录的路径）
fn collect_symlinks(cwd: &Path, names: &[String]) -> Result<Vec<String>> {
    let mut links = Vec::new();
    let mut stack: Vec<PathBuf> = names.iter().map(|name| cwd.join(name)).collect();
    while let Some(path) = stack.pop() {
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            if let Ok(rel) = path.strip_prefix(cwd) {
                links.push(rel.to_string_lossy().to_string());
            }
        } else if meta.is_dir() {
            for entry in fs::read_dir(&path)? {
                stack.push(entry?.path());
            }
        }
    }
    Ok(links)
}

/// 统计文件数与原始字节数：交给 7zz 之前先给 UI 一个确定的总量。
///
/// 7zz 自己会递归，这里的排除只影响统计口径；真正不写进包靠的是 `-xr!` 参数，
/// 两边的匹配规则都来自 [`crate::create::is_excluded`]。
fn measure(
    sources: &[PathBuf],
    exclude_mac: bool,
    exclude: &[String],
) -> Result<(usize, u64, usize)> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut skipped = 0usize;
    let mut stack: Vec<(PathBuf, String)> = Vec::new();
    for source in sources {
        let root_name = source
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        stack.push((source.clone(), root_name));
    }
    while let Some((path, rel)) = stack.pop() {
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if exclude_mac && is_mac_junk(&name) {
                    continue;
                }
                let child_rel = format!("{rel}/{name}");
                if crate::create::is_excluded(&child_rel, exclude) {
                    skipped += 1;
                    continue;
                }
                stack.push((entry.path(), child_rel));
            }
        } else if meta.is_file() {
            files += 1;
            bytes += meta.len();
        }
    }
    Ok((files, bytes, skipped))
}

pub(crate) fn is_mac_junk(name: &str) -> bool {
    name == ".DS_Store" || name == "__MACOSX" || name.starts_with("._")
}

#[cfg(test)]
mod tests {
    use super::parse_progress;

    #[test]
    fn percent_line_carries_current_name() {
        // 真机 `7zz a -bsp1` 的样子：前面补空格，名字在 ` - ` 之后
        let (pct, current) = parse_progress(b" 12% 3 - dir/sub/file.txt\r").unwrap();
        assert_eq!(pct, 12);
        assert_eq!(current, "dir/sub/file.txt");
    }

    #[test]
    fn scan_line_uses_plus_separator() {
        let (pct, current) = parse_progress(b"  0% 1 + photos\r").unwrap();
        assert_eq!(pct, 0);
        assert_eq!(current, "photos");
    }

    #[test]
    fn line_without_name_still_yields_percent() {
        let (pct, current) = parse_progress(b"  7% 2\r").unwrap();
        assert_eq!(pct, 7);
        assert!(current.is_empty());
    }

    #[test]
    fn non_progress_line_is_ignored() {
        assert!(parse_progress(b"7-Zip (z) 23.01 (arm64)\r").is_none());
        assert!(parse_progress(b"\r").is_none());
    }
}
