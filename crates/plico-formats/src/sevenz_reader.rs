use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use plico_core::{
    apply_metadata, resolve_target, sanitize_entry_path, write_entry_stream, ArchiveInfo,
    ArchiveReader, DirStamps, Entry, ExtractOptions, ExtractReport, Format, PlicoError, Progress,
    Result,
};
use sevenz_rust::{Password, SevenZArchiveEntry, SevenZReader as RawSevenZReader};

/// 7z 读取器。
///
/// 7z 的条目表在头部就有，列目录不需要解压；但内容是按“块”（folder）压缩的，
/// 块内多个文件共享一条压缩流，所以解压是顺序流过整块，不能随机跳读。
/// 走的是 sevenz-rust 的流式接口：每个条目给一个 `Read`，读多少写多少。
pub struct SevenZReader {
    path: PathBuf,
    info: ArchiveInfo,
    entries: Vec<Entry>,
    /// 加密头（`-mhe=on`）且还没给密码：连文件名都拿不到，
    /// 条目表要等 caller 带着密码重新打开。
    locked: bool,
}

impl SevenZReader {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_password(path, None)
    }

    /// 带密码打开。加密头的包在没密码时只能拿到一个「锁定」的读取器：
    /// 条目为空、标 `headerEncrypted`，由界面去问密码。
    pub fn open_with_password(path: &Path, password: Option<&str>) -> Result<Self> {
        let archive = match load(path, password) {
            Ok(archive) => archive,
            Err(err) => {
                // 加密头：连条目表都读不出来。没给密码就交个锁定态回去，
                // 给了密码还打不开，那才是密码不对或者包坏了。
                if password.map(|v| v.is_empty()).unwrap_or(true)
                    && matches!(err, PlicoError::PasswordRequired)
                {
                    let mut info = ArchiveInfo::new(Format::SevenZip, &[]);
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
                // 给了密码还说要密码，只能是密码不对
                return Err(hint_password(err, password));
            }
        };

        // sevenz-rust 不暴露块内容方法，AES 只能自己认：7z 的加密方法 ID 是
        // 06 F1 07 01，编码头就在文件开头，扫一下就能知道内容是否加密。
        // 已经带密码进来时，内容是否加密由「无密码能不能读」决定，用不带密码的
        // 那次探测来判，避免把已解锁的包误标成加密。
        let encrypted = looks_encrypted(path);
        // 带密码能开、不带密码开不了，说明头部本身也加密了（-mhe=on）
        let header_encrypted = password.map(|value| !value.is_empty()).unwrap_or(false)
            && matches!(load(path, None).err(), Some(PlicoError::PasswordRequired));
        let mut entries = Vec::with_capacity(archive.archive().files.len());
        for file in &archive.archive().files {
            let mut entry = to_entry(file);
            entry.encrypted = encrypted && entry.size > 0;
            entries.push(entry);
        }
        let mut info = ArchiveInfo::new(Format::SevenZip, &entries);
        info.encrypted = encrypted;
        info.header_encrypted = header_encrypted;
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
        if self.locked || (self.info.encrypted && options.password.is_none()) {
            return Err(PlicoError::PasswordRequired);
        }
        // 有 7zz 就交给它：7z 的 LZMA/LZMA2 解码是纯 CPU 活，7zz 按块开线程，
        // 单线程的 sevenz-rust 在同样物料上慢约 4 倍。拿不到二进制时退回纯 Rust，
        // 保证「没有随包二进制」的场景仍然能解。
        if let Some(cli) = crate::sevenzip_cli::find_7zz() {
            return self.extract_via_cli(&cli, options, on_progress, should_cancel);
        }
        self.extract_rust(options, on_progress, should_cancel)
    }

    /// 走 7zz 的解压。
    ///
    /// 两条路：目标目录里不可能有同名文件时**直接解到目标**（省一份暂存体积、
    /// 少一次搬运）；可能有冲突、只解部分条目、或要续传记账时，先解到暂存再
    /// 按策略搬——路径降级与冲突处理仍全在 plico-core，行为与纯 Rust 路径一致。
    fn extract_via_cli(
        &self,
        cli: &Path,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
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

        if self.can_extract_directly(options) {
            std::fs::create_dir_all(&options.dest)?;
            // 直解是 7zz 一个进程写完的，中途取消/出错会留下半截文件。
            // 先记下「这次之前不存在的顶层项」，失败时整棵收回去，
            // 免得下次重来撞上一堆半成品。
            let created: Vec<PathBuf> = self
                .entries
                .iter()
                .filter_map(|e| e.path.split('/').next())
                .filter(|name| !name.is_empty())
                .map(|name| options.dest.join(name))
                .filter(|path| !path.exists())
                .collect();

            let outcome = crate::stage::stage_extract(
                cli,
                &self.path,
                &options.dest,
                None,
                options.password.as_deref(),
                bytes_total,
                on_progress,
                should_cancel,
            );
            if let Err(err) = outcome {
                for path in &created {
                    if path.is_dir() {
                        let _ = std::fs::remove_dir_all(path);
                    } else {
                        let _ = std::fs::remove_file(path);
                    }
                }
                return Err(err);
            }

            // 7zz 不建「只有目录项、没有文件」的空目录，这里按条目表补一遍；
            // 目录的 mtime 也会被写入子文件顶掉，统一放到最后倒序套回去
            let mut dirs = DirStamps::default();
            for entry in self.entries.iter() {
                if !entry.is_dir || !options.accepts(&entry.path) {
                    continue;
                }
                let Ok(rel) = sanitize_entry_path(&options.mapped(&entry.path)) else {
                    continue;
                };
                let target = options.dest.join(rel);
                std::fs::create_dir_all(&target)?;
                dirs.add(
                    target,
                    if options.preserve_mode { entry.mode } else { None },
                    entry.mtime,
                );
            }
            dirs.finish();

            // 直解没有逐条写的时机，收尾一次性记账：整包成功后才算写完
            for entry in self.entries.iter() {
                if !entry.is_dir && options.accepts(&entry.path) {
                    options.mark_done(&entry.path);
                }
            }
            on_progress(Progress {
                files_done: files_total,
                files_total,
                bytes_done: bytes_total,
                bytes_total,
                current: String::new(),
            });
            return Ok(ExtractReport {
                files: files_total,
                bytes: bytes_total,
                skipped: 0,
                unsafe_entries: 0,
            });
        }

        let stage = crate::stage::stage_dir(options, "7z");
        std::fs::create_dir_all(&stage)?;
        let mut report = ExtractReport::default();
        let outcome = crate::stage::stage_extract(
            cli,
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

    /// 能不能把整包直接解到目标目录。
    ///
    /// 判断标准只有一个：**不会撞上任何已存在的路径**。给了排除集合（续传）、
    /// 只解部分条目、有条目路径不干净（需要净化成跳过）时都不行；冲突策略不是
    /// 覆盖时，但凡顶层已经存在也得走暂存那条路。
    fn can_extract_directly(&self, options: &ExtractOptions) -> bool {
        if options.only.is_some() || options.skip_entries.is_some() || options.root_remap.is_some()
        {
            return false;
        }
        let clean = self
            .entries
            .iter()
            .all(|e| e.path.is_empty() || sanitize_entry_path(&e.path).is_ok());
        if !clean {
            return false;
        }
        if options.conflict == plico_core::ConflictPolicy::Overwrite {
            return true;
        }
        // 保留两者 / 跳过 / 每次询问：只要顶层没有任何同名项，里面就不可能撞
        self.entries
            .iter()
            .filter_map(|e| e.path.split('/').next())
            .filter(|name| !name.is_empty())
            .all(|name| !options.dest.join(name).exists())
    }

    fn extract_rust(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        let mut archive = load(&self.path, options.password.as_deref())?;

        let mut report = ExtractReport::default();
        let mut dirs = DirStamps::default();
        // 本次新建的目录：解压失败（密码错、损坏）时要收回去，
        // 否则下一次重试会撞上一堆半成品目录，解到 `docs (1)` 里去
        let mut created: Vec<PathBuf> = Vec::new();
        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path) && !options.is_done(&e.path))
            .count();
        let bytes_total = self.info.total_size;

        // 回调里只能返回 sevenz 自己的错误，所以真正的结果先存在外面。
        let mut failure: Option<PlicoError> = None;

        let outcome = archive.for_each_entries(|file, reader| {
            if should_cancel() {
                failure = Some(PlicoError::Cancelled);
                return Ok(false);
            }

            let name = normalize_name(file.name());
            if name.is_empty() || file.is_anti_item || !options.accepts(&name) {
                return Ok(true);
            }
            if !file.is_directory() && options.is_done(&name) {
                report.skipped += 1;
                return Ok(true);
            }

            // 7z 的时间戳按 UTC 存，`to_unix_time` 直接给秒
            let stamp_mtime = if file.has_last_modified_date {
                Some(file.last_modified_date().to_unix_time() as i64)
            } else {
                None
            };

            let stamp_mode = if options.preserve_mode {
                unix_mode_of(file)
            } else {
                None
            };

            if file.is_directory() {
                match resolve_target(
                    &options.dest,
                    &options.mapped(&name),
                    plico_core::ConflictPolicy::Overwrite,
                ) {
                    Ok(Some(dir)) => {
                        let existed = dir.exists();
                        if let Err(err) = std::fs::create_dir_all(&dir) {
                            failure = Some(PlicoError::Io(err));
                            return Ok(false);
                        }
                        if !existed {
                            created.push(dir.clone());
                        }
                        dirs.add(dir, stamp_mode, stamp_mtime);
                    }
                    Ok(None) => report.skipped += 1,
                    Err(_) => report.unsafe_entries += 1,
                }
                return Ok(true);
            }

            let target = match options.target(&name) {
                Ok(Some(target)) => target,
                Ok(None) => {
                    report.skipped += 1;
                    return Ok(true);
                }
                Err(_) => {
                    report.unsafe_entries += 1;
                    return Ok(true);
                }
            };

            let written = write_entry_stream(
                &target,
                reader,
                file.size(),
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
            );

            match written {
                Ok(_) => {
                    apply_metadata(&target, stamp_mode, stamp_mtime);
                    report.files += 1;
                    options.mark_done(&name);
                    Ok(true)
                }
                Err(err) => {
                    failure = Some(err);
                    Ok(false)
                }
            }
        });

        if let Some(err) = failure {
            rollback_dirs(&created);
            return Err(hint_password(err, options.password.as_deref()));
        }
        if let Err(err) = outcome {
            rollback_dirs(&created);
            return Err(hint_password(map_error(err), options.password.as_deref()));
        }

        // 没有内容流的条目不会进 for_each_entries（空目录就是这种），
        // 只能按条目表补一遍；放在解压成功之后，密码错时才不会留下空目录。
        for entry in &self.entries {
            if !entry.is_dir || !options.accepts(&entry.path) {
                continue;
            }
            if let Ok(Some(dir)) = resolve_target(
                &options.dest,
                &options.mapped(&entry.path),
                plico_core::ConflictPolicy::Overwrite,
            ) {
                let existed = dir.exists();
                std::fs::create_dir_all(&dir)?;
                if !existed {
                    created.push(dir.clone());
                }
                dirs.add(
                    dir,
                    if options.preserve_mode { entry.mode } else { None },
                    entry.mtime,
                );
            }
        }
        dirs.finish();
        Ok(report)
    }

    /// 校验：把每个条目读到底，7z 会在流结束时检查 CRC。
    pub fn verify(
        &self,
        password: Option<&str>,
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<u64> {
        if self.locked {
            return Err(PlicoError::PasswordRequired);
        }
        // 校验（CRC）同样吃 CPU，能走 7zz 就走 7zz
        if let Some(cli) = crate::sevenzip_cli::find_7zz() {
            crate::stage::cli_verify(&cli, &self.path, password, should_cancel)?;
            return Ok(self.info.total_size);
        }
        let mut archive = load(&self.path, password)?;
        let mut bytes = 0u64;
        let mut failure: Option<PlicoError> = None;

        let outcome = archive.for_each_entries(|file, reader| {
            if should_cancel() {
                failure = Some(PlicoError::Cancelled);
                return Ok(false);
            }
            if !file.has_stream || file.is_directory() {
                return Ok(true);
            }
            let mut sink = std::io::sink();
            match std::io::copy(reader, &mut sink) {
                Ok(n) => {
                    bytes += n;
                    Ok(true)
                }
                Err(err) => {
                    failure = Some(PlicoError::Io(err));
                    Ok(false)
                }
            }
        });

        if let Some(err) = failure {
            return Err(hint_password(err, password));
        }
        outcome.map_err(|err| hint_password(map_error(err), password))?;
        Ok(bytes)
    }
}

impl ArchiveReader for SevenZReader {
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
        let target = normalize_name(path);
        match self.read_entry_once(&target, limit, password, true) {
            Ok(bytes) => Ok(bytes),
            // 命中目标就早退会让所在块的 CRC 对不上，7z 报成「可能是密码错」。
            // 数据其实已经拿到了，完整走一遍再取一次。
            Err(_) => self
                .read_entry_once(&target, limit, password, false)
                .map_err(|err| hint_password(err, password)),
        }
    }
}

impl SevenZReader {
    fn read_entry_once(
        &self,
        target: &str,
        limit: Option<usize>,
        password: Option<&str>,
        stop_early: bool,
    ) -> Result<Vec<u8>> {
        let mut archive = load(&self.path, password)?;
        let mut found: Option<Vec<u8>> = None;

        let outcome = archive.for_each_entries(|file, reader| {
            if found.is_some() && stop_early {
                return Ok(false);
            }
            if normalize_name(file.name()) != target {
                if !stop_early {
                    // 加密块的 CRC 要求把每条流读到底，跳过会让整个块校验失败
                    std::io::copy(reader, &mut std::io::sink()).map_err(sevenz_rust::Error::from)?;
                }
                return Ok(true);
            }
            let mut buf = Vec::new();
            let read = match limit {
                Some(max) => reader.take(max as u64).read_to_end(&mut buf),
                None => reader.read_to_end(&mut buf),
            };
            read.map_err(sevenz_rust::Error::from)?;
            found = Some(buf);
            Ok(true)
        });
        outcome.map_err(map_error)?;

        found.ok_or_else(|| PlicoError::EntryNotFound(target.to_string()))
    }
}

fn load(path: &Path, password: Option<&str>) -> Result<RawSevenZReader<File>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(0))?;
    let password = match password {
        Some(text) if !text.is_empty() => Password::from(text),
        _ => Password::empty(),
    };
    RawSevenZReader::new(file, len, password).map_err(map_error)
}

/// 判断内容是否加密：header 常被压缩甚至加密，扫字节不可靠，
/// 直接不带密码试读第一条流——解不出来就说明块用了 AES。
fn looks_encrypted(path: &Path) -> bool {
    let Ok(mut archive) = load(path, None) else {
        return false;
    };
    let mut readable = false;
    let mut locked = false;
    let walked = archive.for_each_entries(|file, reader| {
        if !file.has_stream || file.is_directory() {
            return Ok(true);
        }
        let mut probe = [0u8; 1];
        match reader.read(&mut probe) {
            Ok(_) => readable = true,
            Err(_) => locked = true,
        }
        Ok(false)
    });
    if locked {
        return true;
    }
    // 一条流都没读到就失败了（比如整个 header 被加密）
    !readable && walked.is_err()
}

fn to_entry(file: &SevenZArchiveEntry) -> Entry {
    Entry {
        path: normalize_name(file.name()),
        size: file.size(),
        // 7z 单个条目的压缩后大小取决于所在块，头部没有逐条记录，填 0 表示未知
        compressed: 0,
        mtime: if file.has_last_modified_date {
            Some(file.last_modified_date().to_unix_time() as i64)
        } else {
            None
        },
        mode: if file.windows_attributes != 0 {
            unix_mode_from_attributes(file.windows_attributes)
        } else {
            None
        },
        is_dir: file.is_directory(),
        encrypted: false,
    }
}

/// 7z 在 macOS/Linux 上把 unix 权限位塞进 Windows 属性字段的高 16 位。
fn unix_mode_from_attributes(attributes: u32) -> Option<u32> {
    let mode = attributes >> 16;
    if mode == 0 {
        None
    } else {
        Some(mode)
    }
}

fn normalize_name(raw: &str) -> String {
    raw.replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_string()
}

/// 密码不对时 7z 只会抛解码错误（`Corrupted input data`），照原样报会让人以为包坏了。
/// 已经给了密码的情况下，把「损坏」改判成「密码不对」。
fn hint_password(err: PlicoError, password: Option<&str>) -> PlicoError {
    let provided = password.map(|value| !value.is_empty()).unwrap_or(false);
    if !provided {
        return err;
    }
    // 给了密码还读出「corrupt / checksum」这类错，绝大多数是密码不对：
    // 7z 解出来的是随机字节，解压器当它是坏数据。
    // 已经给了密码还说要密码，那只能是密码不对
    if matches!(err, PlicoError::PasswordRequired) {
        return PlicoError::BadPassword;
    }
    let text = match &err {
        PlicoError::Corrupt(message) => message.to_lowercase(),
        PlicoError::Io(error) => error.to_string().to_lowercase(),
        _ => return err,
    };
    if text.contains("corrupt") || text.contains("checksum") || text.contains("password") {
        return PlicoError::BadPassword;
    }
    err
}

fn map_error(err: sevenz_rust::Error) -> PlicoError {
    match err {
        sevenz_rust::Error::PasswordRequired | sevenz_rust::Error::MaybeBadPassword(_) => {
            PlicoError::PasswordRequired
        }
        sevenz_rust::Error::BadSignature(_) | sevenz_rust::Error::ChecksumVerificationFailed => {
            PlicoError::Corrupt(err.to_string())
        }
        other => PlicoError::Corrupt(other.to_string()),
    }
}

/// 7-Zip 在 Unix 上打包时把 mode 放在 Windows 属性的高 16 位，
/// 并用 0x8000 标出「这个属性里带 Unix 位」。
fn unix_mode_of(file: &SevenZArchiveEntry) -> Option<u32> {
    if !file.has_windows_attributes || file.windows_attributes & 0x8000 == 0 {
        return None;
    }
    Some((file.windows_attributes >> 16) & 0o7777)
}

/// 把本次新建、仍然是空的目录从深到浅删掉；里面有别的东西就不动。
fn rollback_dirs(created: &[PathBuf]) {
    for dir in created.iter().rev() {
        let _ = std::fs::remove_dir(dir);
    }
}
