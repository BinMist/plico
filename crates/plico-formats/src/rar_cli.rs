//! RAR 写入。
//!
//! RAR 是专有格式，7-Zip 只能读不能写，唯一的写入途径是 RARLAB 的 `rar` 命令行。
//! 它不能随包分发（许可不允许），所以这里只做「找得到就用、找不到就说清楚」：
//! 找不到时给一句能照做的提示，而不是甩一个通用的失败。
//!
//! 与 7zz 那条一样，归档内路径以「被拖进来的目录名」为根：把工作目录切到源的父
//! 目录，再把名字传给 rar，产物就与 zip / 7z 的布局一致。

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{PlicoError, Progress, Result};

use crate::create::{resolve_output_path, CreateOptions, CreateReport, SymlinkPolicy};

/// 找不到 `rar` 时给用户的话：说清要装什么、装完不用重启。
const RAR_MISSING: &str =
    "写 RAR 需要 RARLAB 的 rar 命令行（7-Zip 只能读 RAR，写不了）。\
装好就会自动识别：从 rarlab.com 下载 macOS 版，或 `brew install --cask rar`。";

pub fn find_rar() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("PLICO_RAR_CLI") {
        let path = PathBuf::from(explicit);
        if is_executable(&path) {
            return Some(path);
        }
    }

    // 随包分发在许可上不可行，但私下放进 Resources 的构建也认
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in [
                PathBuf::from("rar"),
                PathBuf::from("../Resources/rar"),
                PathBuf::from("../Resources/binaries/rar"),
            ] {
                let candidate = dir.join(rel);
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("rar");
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }

    for candidate in [
        "/opt/homebrew/bin/rar",
        "/usr/local/bin/rar",
        "/Applications/rar/rar",
    ] {
        let path = PathBuf::from(candidate);
        if is_executable(&path) {
            return Some(path);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Plico 的 0–9 档位映射到 RAR 的 -m0..-m5（RAR 只有五档，0 是不压缩）。
fn rar_level(level: u32) -> u32 {
    (level.min(9) * 5 / 9).min(5)
}

pub fn write_with_rar(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    let cli = find_rar().ok_or_else(|| PlicoError::Other(RAR_MISSING.to_string()))?;
    let password = options.password.as_deref().filter(|value| !value.is_empty());

    let (cwd, names) = crate::sevenzip_cli::work_dir_and_names(sources)?;
    let (files, bytes, sizes) = measure(sources, options.exclude_mac)?;

    let archive = resolve_output_path(archive);
    // 和 7zz 那边一样：命令是在 `current_dir(&cwd)` 里跑的，
    // 相对路径会被解析到源目录去，因此统一给绝对路径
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
        .arg("-r")
        .arg("-y")
        // 进度靠逐条 "Adding … OK" 推，不依赖百分比
        .arg("-idp")
        .arg(format!("-m{}", rar_level(options.level)));
    if options.solid {
        command.arg("-s");
    }
    if options.symlinks == SymlinkPolicy::Store {
        command.arg("-ol");
    }
    if options.exclude_mac {
        for pattern in ["-x*.DS_Store", "-x._*", "-x__MACOSX"] {
            command.arg(pattern);
        }
    }
    if let Some(secret) = password {
        // 密码拼进参数：与官方命令行一致；rar 不带值的 -p 只认终端
        if options.header_encryption {
            command.arg(format!("-hp{secret}"));
        } else {
            command.arg(format!("-p{secret}"));
        }
    }
    if let Some(size) = options.split.filter(|size| *size > 0) {
        // 带 b 后缀：按字节算，避免 m / g 的进位差
        command.arg(format!("-v{size}b"));
    }
    command.arg(&archive_abs);
    for name in &names {
        command.arg(name);
    }
    command
        .current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = command.spawn().map_err(PlicoError::Io)?;

    // stderr 一般只有警告，单独抽干，避免管道堵死
    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let mut cancelled = false;
    let mut done_files = 0usize;
    let mut done_bytes = 0u64;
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
            if let Some(name) = added_name(&line) {
                if let Some(size) = sizes.get(&name) {
                    done_files += 1;
                    done_bytes = (done_bytes + size).min(bytes);
                    on_progress(Progress {
                        files_done: done_files,
                        files_total: files,
                        bytes_done: done_bytes,
                        bytes_total: bytes,
                        current: name.clone(),
                    });
                }
            }
        }
    }

    let status = child.wait().map_err(PlicoError::Io)?;
    let stderr_text = String::from_utf8_lossy(&stderr_reader.join().unwrap_or_default()).to_string();

    if cancelled || should_cancel() {
        remove_outputs(&archive);
        return Err(PlicoError::Cancelled);
    }
    if !status.success() {
        remove_outputs(&archive);
        if stderr_text.to_lowercase().contains("password") {
            return Err(PlicoError::BadPassword);
        }
        let hint = stderr_text
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("rar 退出异常");
        return Err(PlicoError::Other(format!(
            "rar 写入失败（退出码 {}）：{hint}",
            status.code().unwrap_or(-1)
        )));
    }

    let outputs = collect_outputs(&archive);
    let parts = if outputs.len() > 1 { outputs.len() } else { 0 };
    Ok(CreateReport {
        files,
        bytes,
        parts,
        dest: outputs.first().cloned().unwrap_or_else(|| archive.clone()),
        outputs,
        ..CreateReport::default()
    })
}

/// `Adding    docs/a.txt                                  OK` → `docs/a.txt`
fn added_name(line: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(line);
    let trimmed = text.trim_end();
    if !trimmed.starts_with("Adding") || !trimmed.ends_with(" OK") {
        return None;
    }
    let body = trimmed["Adding".len()..].trim_end_matches(" OK");
    let name = body.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 分卷时 rar 产出 `x.part1.rar`（新版不补零，老版是 `x.part001.rar`），
/// 按序号排好；不分卷就是单个包。
fn collect_outputs(archive: &Path) -> Vec<PathBuf> {
    let Some(dir) = archive.parent() else {
        return vec![archive.to_path_buf()];
    };
    let Some(file_name) = archive.file_name().map(|s| s.to_string_lossy().to_string()) else {
        return vec![archive.to_path_buf()];
    };
    // rar 分卷按「去掉 .rar 的基名」取名：x.rar → x.part1.rar
    let base = file_name
        .strip_suffix(".rar")
        .or_else(|| file_name.strip_suffix(".RAR"))
        .unwrap_or(&file_name);
    let prefix = format!("{base}.part");
    let mut list: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .map(|name| {
                        let name = name.to_string_lossy();
                        // `x.part1.rar` / `x.part001.rar` 都认，只认全数字段
                        name.starts_with(&prefix)
                            && name.ends_with(".rar")
                            && !name[prefix.len()..name.len() - 4].is_empty()
                            && name[prefix.len()..name.len() - 4]
                                .chars()
                                .all(|c| c.is_ascii_digit())
                    })
                    .unwrap_or(false)
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    if list.is_empty() {
        vec![archive.to_path_buf()]
    } else {
        list.sort();
        list
    }
}

fn remove_outputs(archive: &Path) {
    let _ = fs::remove_file(archive);
    for path in collect_outputs(archive) {
        let _ = fs::remove_file(path);
    }
}

/// 数一遍要进包的文件，同时留一张「归档内路径 → 大小」的表给进度用。
fn measure(sources: &[PathBuf], exclude_mac: bool) -> Result<(usize, u64, HashMap<String, u64>)> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut sizes = HashMap::new();

    // 归档内名字与 work_dir_and_names 一致（单个源用父目录，多个源用公共父目录）
    let (_, names) = crate::sevenzip_cli::work_dir_and_names(sources)?;
    let mut stack: Vec<(PathBuf, String)> = sources
        .iter()
        .zip(names.iter())
        .map(|(source, name)| (source.clone(), name.clone()))
        .collect();

    while let Some((path, name)) = stack.pop() {
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.is_dir() {
            let entries = match fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let child = entry.file_name().to_string_lossy().to_string();
                if exclude_mac && crate::sevenzip_cli::is_mac_junk(&child) {
                    continue;
                }
                stack.push((entry.path(), format!("{name}/{child}")));
            }
        } else if meta.is_file() {
            files += 1;
            bytes += meta.len();
            sizes.insert(name.clone(), meta.len());
        }
    }
    Ok((files, bytes, sizes))
}
