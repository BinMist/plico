use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use plico_core::{
    resolve_target, write_entry_stream, ArchiveInfo, ArchiveReader, Entry, ExtractOptions,
    ExtractReport, Format, PlicoError, Progress, Result,
};

/// ZIP 读取器。
///
/// P0 用 central directory 一次性读完条目；P1 会改成按需 mmap，
/// 但对外接口不变。
pub struct ZipReader {
    path: PathBuf,
    info: ArchiveInfo,
    entries: Vec<Entry>,
}

/// zip 的日期是 DOS 格式的"本地墙钟"，这里换算成 Unix 秒。
///
/// 先按 UTC 算出天数，再减去那一刻的系统时区偏移——不做这一步，国内用户
/// 看到的修改时间会整体早 8 小时。
fn msdos_to_unix(dt: zip::DateTime) -> Option<i64> {
    if !dt.is_valid() {
        return None;
    }
    let days = days_from_civil(
        i64::from(dt.year()),
        i64::from(dt.month()),
        i64::from(dt.day()),
    );
    let local = days * 86_400
        + i64::from(dt.hour()) * 3_600
        + i64::from(dt.minute()) * 60
        + i64::from(dt.second());
    Some(local - local_offset(local))
}

/// Howard Hinnant 的 days_from_civil，避免为几行日期换算拉一个日期库。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(unix)]
fn local_offset(epoch: i64) -> i64 {
    // SAFETY: localtime_r 只往我们给的 tm 里写，不碰全局缓冲
    unsafe {
        let stamp = epoch as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&stamp, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff as i64
        }
    }
}

#[cfg(not(unix))]
fn local_offset(_epoch: i64) -> i64 {
    0
}

impl ZipReader {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;

        let mut entries = Vec::with_capacity(archive.len());
        for idx in 0..archive.len() {
            // raw 不解密，才能只读元数据就判断是否加密；by_index 遇到加密条目会直接报错
            let file = archive
                .by_index_raw(idx)
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?;
            entries.push(Entry {
                path: normalize_name(&decode_name(file.name_raw())),
                size: file.size(),
                compressed: file.compressed_size(),
                mtime: file.last_modified().and_then(msdos_to_unix),
                mode: file.unix_mode(),
                is_dir: file.is_dir(),
                encrypted: file.encrypted(),
            });
        }

        let info = ArchiveInfo::new(Format::Zip, &entries);
        Ok(Self {
            path: path.to_path_buf(),
            info,
            entries,
        })
    }

    /// 流式解压：逐个条目拷贝到目标文件，全程只占一个 64KB 缓冲。
    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        if self.info.encrypted && options.password.is_none() {
            return Err(PlicoError::PasswordRequired);
        }

        let mut report = ExtractReport::default();
        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path))
            .count();
        let bytes_total = self.info.total_size;

        let file = File::open(&self.path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;

        for idx in 0..archive.len() {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }

            let mut entry = match options.password.as_deref() {
                Some(pwd) => archive.by_index_decrypt(idx, pwd.as_bytes()),
                None => archive.by_index(idx),
            }
            .map_err(|e| match e {
                zip::result::ZipError::InvalidPassword => PlicoError::BadPassword,
                other => PlicoError::Corrupt(other.to_string()),
            })?;
            let normalized = normalize_name(&decode_name(entry.name_raw()));

            if normalized.is_empty() {
                continue;
            }
            // 只解指定条目时，目录条目按需创建（父目录随后由文件写入时补）
            if !options.accepts(&normalized) {
                continue;
            }

            if entry.is_dir() {
                // 目录路径同样要过净化，否则 `../` 目录也能建到外面去
                match resolve_target(&options.dest, &normalized, options.conflict) {
                    Ok(Some(dir)) => std::fs::create_dir_all(&dir)?,
                    Ok(None) => report.skipped += 1,
                    Err(_) => report.unsafe_entries += 1,
                }
                continue;
            }

            let target = match resolve_target(&options.dest, &normalized, options.conflict) {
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

            let declared = entry.size();
            let written = write_entry_stream(
                &target,
                &mut entry,
                declared,
                &mut |chunk| {
                    report.bytes += chunk;
                    on_progress(Progress {
                        files_done: report.files,
                        files_total,
                        bytes_done: report.bytes,
                        bytes_total,
                        current: normalized.clone(),
                    });
                },
                should_cancel,
            )?;

            report.files += 1;
            let _ = written;
            // 空文件没有数据块，上面的回调一次都不会进；每收一个条目补报一次，
            // 否则全是 0 字节的包（脚本生成的目录树很常见）进度条会一直停在 0%
            on_progress(Progress {
                files_done: report.files,
                files_total,
                bytes_done: report.bytes,
                bytes_total,
                current: normalized,
            });
        }

        Ok(report)
    }

    /// 校验：逐条读到底，zip crate 会在流末尾比对 CRC32。
    pub fn verify(
        &self,
        password: Option<&str>,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<u64> {
        if self.info.encrypted && password.is_none() {
            return Err(PlicoError::PasswordRequired);
        }

        let file = File::open(&self.path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;

        let files_total = self.entries.iter().filter(|e| !e.is_dir).count();
        let bytes_total = self.info.total_size;
        let mut bytes = 0u64;
        let mut files = 0usize;

        for idx in 0..archive.len() {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            let mut entry = if let Some(pwd) = password {
                archive
                    .by_index_decrypt(idx, pwd.as_bytes())
                    .map_err(|e| PlicoError::Corrupt(e.to_string()))?
            } else {
                archive
                    .by_index(idx)
                    .map_err(|e| PlicoError::Corrupt(e.to_string()))?
            };
            if entry.is_dir() {
                continue;
            }
            let name = decode_name(entry.name_raw());
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                if should_cancel() {
                    return Err(PlicoError::Cancelled);
                }
                let read = entry.read(&mut buf).map_err(PlicoError::from)?;
                if read == 0 {
                    break;
                }
                bytes += read as u64;
                on_progress(Progress {
                    files_done: files,
                    files_total,
                    bytes_done: bytes,
                    bytes_total,
                    current: name.clone(),
                });
            }
            files += 1;
        }

        Ok(bytes)
    }
}

impl ArchiveReader for ZipReader {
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
        let file = File::open(&self.path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;
        let target = normalize_name(path);

        if self.info.encrypted && password.is_none() {
            return Err(PlicoError::PasswordRequired);
        }

        for idx in 0..archive.len() {
            let mut entry = match password {
                Some(pwd) => archive.by_index_decrypt(idx, pwd.as_bytes()),
                None => archive.by_index(idx),
            }
            .map_err(|e| match e {
                zip::result::ZipError::InvalidPassword => PlicoError::BadPassword,
                other => PlicoError::Corrupt(other.to_string()),
            })?;
            if normalize_name(&decode_name(entry.name_raw())) != target || entry.is_dir() {
                continue;
            }
            let mut buf = Vec::new();
            match limit {
                Some(max) => {
                    entry
                        .take(max as u64)
                        .read_to_end(&mut buf)
                        .map_err(PlicoError::from)?;
                }
                None => {
                    entry.read_to_end(&mut buf).map_err(PlicoError::from)?;
                }
            }
            return Ok(buf);
        }
        Err(PlicoError::EntryNotFound(path.to_string()))
    }
}

/// 条目名解码。
///
/// zip 规范说名字是"UTF-8 或 CP437"，但 Windows 上的中文压缩工具历来往里塞 GBK：
/// 带 UTF-8 标志位时 `name_raw()` 本身就是合法 UTF-8，直接取；解不出来就按 GBK
/// （GB18030 超集）试一次，仍失败再由 `decode` 的替换字符兜底——宁可显示乱码，
/// 也不该整包打不开。
fn decode_name(raw: &[u8]) -> String {
    match std::str::from_utf8(raw) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let (text, _, _) = encoding_rs::GBK.decode(raw);
            text.into_owned()
        }
    }
}

/// 归档内部路径统一成 `/` 分隔、去掉 `./` 前缀，目录条目去掉尾部的 `/`。
/// 目录与否由 `is_dir` 表达，路径里不再保留分隔符，避免表格里出现 `docs//`。
fn normalize_name(raw: &str) -> String {
    let replaced = raw.replace('\\', "/");
    let without_dot = replaced.strip_prefix("./").unwrap_or(&replaced);
    without_dot.trim_end_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::days_from_civil;

    /// 日期换算不引库，就得自己钉几个已知点
    #[test]
    fn civil_days_match_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2024, 12, 12), 20_069);
    }
}
