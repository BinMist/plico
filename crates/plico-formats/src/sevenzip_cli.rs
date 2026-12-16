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

/// 同进程内多线程建包时给临时清单文件编号，避免名字撞车。
static LIST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
    candidates: &[crate::create::Candidate],
    skipped: usize,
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

    let (cwd, _) = work_dir_and_names(sources)?;
    // 条目表用 collect 那一份：排除、符号链接、mac 垃圾都已经在这一步筛过了。
    // 不再让 7zz 自己递归——它默认跟随符号链接，遇上环会打一堆 errno 然后整体退出 1。
    let mut names: Vec<String> = Vec::new();
    for candidate in candidates.iter() {
        let name = candidate
            .source
            .strip_prefix(&cwd)
            .map(|rel| rel.to_string_lossy().to_string())
            .unwrap_or_else(|_| candidate.name.clone());
        if candidate.is_dir {
            // 只有「磁盘上真的空」的目录才能写进清单：7zz 见到目录名会整棵重扫，
            // 一旦目录里还有东西（被排除的 *.log、符号链接、mac 垃圾），它就会把这些
            // 重新塞进包里——排除规则失效，符号链接环还会把整包拖失败。
            // 非空目录不写：子项的路径自带目录，解包时照样会建出来。
            match fs::read_dir(&candidate.source) {
                Ok(mut iter) => {
                    if iter.next().is_some() {
                        continue;
                    }
                }
                Err(_) => continue,
            }
        }
        names.push(name);
    }
    let files = candidates.iter().filter(|item| !item.is_dir).count();
    let bytes: u64 = candidates
        .iter()
        .filter(|item| !item.is_dir)
        .map(|item| fs::metadata(&item.source).map(|meta| meta.len()).unwrap_or(0))
        .sum();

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
    // 自定义排除与符号链接策略都已在清单里体现，7zz 只看清单，不再自己递归
    if password.is_some() {
        // 头部加密是可选项：开了连文件名都要密码才能看
        command.arg(if options.header_encryption { "-mhe=on" } else { "-mhe=off" });
        // `-p` 不带值，让 7zz 从 stdin 读，避免密码出现在 ps 里
        command.arg("-p");
    }
    // 清单写成临时文件交给 7zz（`@file`）：几十万条也不会撞参数长度上限。
    // 但 7zz 读清单时按老口径解码，非 BMP 字符（emoji 之类 4 字节 UTF-8）会被判成
    // 「Incorrect item in listfile」直接退出 7——这类名字只能走命令行参数（execve 传字节，没有编码问题）。
    let (listed, direct): (Vec<String>, Vec<String>) = names
        .into_iter()
        .partition(|name| name.chars().all(|ch| (ch as u32) <= 0xFFFF && ch != '\n' && ch != '\r'));
    let list_path = std::env::temp_dir().join(format!(
        // 名字里必须有自增序号：只靠 pid + 纳秒不够，同进程两个线程可能拿到同一个纳秒，
        // 于是清单文件互相覆盖，先跑完的那个 remove_file 把另一个正在读的清单删掉，
        // 7zz 就报 `errno=2` 退出 1（tests/batch.rs 曾因此偶发少一个包）。
        "plico-7z-{}-{}-{}.list",
        std::process::id(),
        LIST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    fs::write(&list_path, format!("{}\n", listed.join("\n")))?;
    command.arg("-y").arg("-bsp1").arg(&archive_abs);
    if !listed.is_empty() {
        command.arg(format!("@{}", list_path.display()));
    }
    for name in &direct {
        command.arg(name);
    }
    command
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // stderr 另起线程读：既不会写满缓冲卡死，失败时还能把 7zz 的原话带出来
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(PlicoError::Io)?;
    let stderr_tail = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut collected = Vec::new();
            let mut scratch = [0u8; 512];
            while let Ok(read) = pipe.read(&mut scratch) {
                if read == 0 {
                    break;
                }
                collected.extend_from_slice(&scratch[..read]);
                if collected.len() > 8192 {
                    collected.drain(..collected.len() - 8192);
                }
            }
            String::from_utf8_lossy(&collected).trim().to_string()
        })
    });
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
    let _ = fs::remove_file(&list_path);
    let detail = stderr_tail
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    if cancelled {
        let _ = fs::remove_file(&archive_abs);
        return Err(PlicoError::Cancelled);
    }
    if !status.success() {
        let _ = fs::remove_file(&archive_abs);
        let code = status.code().unwrap_or(-1);
        return Err(PlicoError::Other(if detail.is_empty() {
            format!("7zz 退出码 {code}（密码为空、路径不可读或磁盘满了都会这样）")
        } else {
            format!("7zz 退出码 {code}：{detail}")
        }));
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
