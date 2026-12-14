use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::zip_time::msdos_to_unix;
use plico_core::{
    apply_metadata, resolve_target, write_entry_stream, ArchiveInfo, ArchiveReader, DirStamps,
    Entry, ExtractOptions, ExtractReport, Format, PlicoError, Progress, Result,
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

    /// 解压：先串行规划落点，再按条并行解。
    ///
    /// zip 的条目之间互相独立（不存在固实压缩），deflate 流各解各的，天然可以
    /// 并行；真正需要串行的是「决定落到哪个文件名」——撞名策略与目录条目都得
    /// 按归档顺序算，否则两个并发的 `exists()` 会同时看到「不存在」。
    ///
    /// 每个工作线程各自持有一份 `ZipArchive`：`zip` crate 的读取接口要 `&mut`，
    /// 共享得加锁，而重开一次只解析中央目录（几 MB），比锁竞争便宜。
    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        if self.info.encrypted && options.password.is_none() {
            return Err(PlicoError::PasswordRequired);
        }
        // 进来就已经被取消（用户点了「取消」才轮到这条任务）就连目录都别建：
        // 否则规划阶段建出的空目录会留下来，看上去像是解了一半
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }

        let mut report = ExtractReport::default();
        // 目录的 mtime 会被写文件这个动作刷新，只能等全部写完再倒序回填
        let mut dirs = DirStamps::default();
        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path) && !options.is_done(&e.path))
            .count();
        let bytes_total = self.info.total_size;

        // ── 元数据：先把 `__MACOSX/…/._name` 里的扩展属性收进内存 ──────────
        // 这些条目本身不是要解出来的文件，落盘只会让用户多看到一堆 `._*` 垃圾。
        let xattrs = self.collect_xattrs(options.password.as_deref())?;

        // ── 规划：串行算好每条要写的目标路径 ──────────────────────────────
        let mut jobs: Vec<Job> = Vec::new();
        let mut planned: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for (idx, entry) in self.entries.iter().enumerate() {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            let normalized = &entry.path;
            if normalized.is_empty() || !options.accepts(normalized) {
                continue;
            }
            // AppleDouble 记录：内容已经进了 xattrs，不再当成文件解
            if normalized == "__MACOSX" || normalized.starts_with("__MACOSX/") {
                continue;
            }
            if options.is_done(normalized) {
                report.skipped += 1;
                continue;
            }
            if entry.is_dir {
                // 目录路径同样要过净化，否则 `../` 目录也能建到外面去
                // 目录撞名只会合并，不改名：改名的是文件，否则子文件跟着跑错地方
                match resolve_target(
                    &options.dest,
                    &options.mapped(normalized),
                    plico_core::ConflictPolicy::Overwrite,
                ) {
                    Ok(Some(dir)) => {
                        std::fs::create_dir_all(&dir)?;
                        dirs.add(dir, entry.mode, entry.mtime);
                    }
                    Ok(None) => report.skipped += 1,
                    Err(_) => report.unsafe_entries += 1,
                }
                continue;
            }
            let target = match options.target(normalized) {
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
            let Some(target) = claim(target, &mut planned, options.conflict) else {
                report.skipped += 1;
                continue;
            };
            jobs.push(Job {
                idx,
                name: normalized.clone(),
                target,
                mode: if options.preserve_mode { entry.mode } else { None },
                mtime: entry.mtime,
                attrs: xattrs.get(normalized).cloned().unwrap_or_default(),
            });
        }

        if jobs.is_empty() {
            dirs.finish();
            return Ok(report);
        }

        // ── 执行：按条并行 ────────────────────────────────────────────
        let workers = worker_count(jobs.len());
        let stop = AtomicBool::new(false);
        let bytes = AtomicU64::new(0);
        let files = AtomicUsize::new(0);
        let done_workers = AtomicUsize::new(0);
        let next = AtomicUsize::new(0);
        let current = Mutex::new(jobs[0].name.clone());
        let failure: Mutex<Option<PlicoError>> = Mutex::new(None);
        let password = options.password.clone();

        let emit = |on_progress: &mut dyn FnMut(Progress), report: &mut ExtractReport| {
            report.bytes = bytes.load(Ordering::Relaxed);
            report.files = files.load(Ordering::Relaxed);
            let name = current.lock().map(|g| g.clone()).unwrap_or_default();
            on_progress(Progress {
                files_done: report.files,
                files_total,
                bytes_done: report.bytes,
                bytes_total,
                current: name,
            });
        };

        let mut cancelled = false;
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let outcome = self.work(
                        &jobs,
                        &next,
                        &stop,
                        &bytes,
                        &files,
                        &current,
                        &failure,
                        password.as_deref(),
                        options,
                    );
                    if let Err(err) = outcome {
                        record_failure(&failure, &stop, err);
                    }
                    done_workers.fetch_add(1, Ordering::Relaxed);
                });
            }

            // 主线程只做两件事：把进度往外报（回调不是 Sync，只能在主线程调）、
            // 以及盯着取消信号把 stop 立起来。
            let mut last_emit = Instant::now() - Duration::from_millis(100);
            loop {
                if should_cancel() {
                    stop.store(true, Ordering::Relaxed);
                    cancelled = true;
                }
                if last_emit.elapsed() >= Duration::from_millis(50) {
                    emit(on_progress, &mut report);
                    last_emit = Instant::now();
                }
                if done_workers.load(Ordering::Relaxed) == workers {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });

        // 取消或失败都会让部分条目没落地：报出去之前先把已完成的数量对齐
        emit(on_progress, &mut report);
        if let Some(err) = failure.into_inner().unwrap() {
            return Err(err);
        }
        if cancelled {
            return Err(PlicoError::Cancelled);
        }

        dirs.finish();
        Ok(report)
    }

    /// 把 `__MACOSX/…/._name` 里的扩展属性读出来，按「真实条目路径」建索引。
    ///
    /// 单条上限 4 MB：元数据再大也不值得为它卡住解压，超过就当作没有。
    fn collect_xattrs(
        &self,
        password: Option<&str>,
    ) -> Result<std::collections::HashMap<String, Vec<(String, Vec<u8>)>>> {
        const LIMIT: u64 = 4 * 1024 * 1024;
        let mut map = std::collections::HashMap::new();
        let has_any = self
            .entries
            .iter()
            .any(|entry| entry.path.starts_with("__MACOSX/"));
        if !has_any {
            return Ok(map);
        }

        let file = File::open(&self.path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;
        for (idx, entry) in self.entries.iter().enumerate() {
            let Some(target) = apple_double_target(&entry.path) else {
                continue;
            };
            if entry.size > LIMIT {
                continue;
            }
            let mut buffer = Vec::with_capacity(entry.size as usize);
            let read = match password {
                Some(pwd) => archive
                    .by_index_decrypt(idx, pwd.as_bytes())
                    .map_err(|_| PlicoError::BadPassword)
                    .and_then(|mut handle| {
                        handle
                            .read_to_end(&mut buffer)
                            .map_err(|e| PlicoError::Corrupt(e.to_string()))
                    }),
                None => archive
                    .by_index(idx)
                    .map_err(|e| PlicoError::Corrupt(e.to_string()))
                    .and_then(|mut handle| {
                        handle
                            .read_to_end(&mut buffer)
                            .map_err(|e| PlicoError::Corrupt(e.to_string()))
                    }),
            };
            if read.is_err() {
                continue;
            }
            let attrs = crate::xattr::parse_apple_double(&buffer);
            if !attrs.is_empty() {
                map.insert(target, attrs);
            }
        }
        Ok(map)
    }

    /// 工作线程的主循环：抢一条做一条，抢不到就退出。
    #[allow(clippy::too_many_arguments)]
    fn work(
        &self,
        jobs: &[Job],
        next: &AtomicUsize,
        stop: &AtomicBool,
        bytes: &AtomicU64,
        files: &AtomicUsize,
        current: &Mutex<String>,
        failure: &Mutex<Option<PlicoError>>,
        password: Option<&str>,
        options: &ExtractOptions,
    ) -> Result<()> {
        let file = File::open(&self.path)?;
        let mut archive =
            zip::ZipArchive::new(file).map_err(|e| PlicoError::Corrupt(e.to_string()))?;

        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(job) = jobs.get(index) else {
                return Ok(());
            };
            if let Ok(mut guard) = current.lock() {
                *guard = job.name.clone();
            }

            let mut entry = match password {
                Some(pwd) => archive.by_index_decrypt(job.idx, pwd.as_bytes()),
                None => archive.by_index(job.idx),
            }
            .map_err(|e| match e {
                zip::result::ZipError::InvalidPassword => PlicoError::BadPassword,
                other => PlicoError::Corrupt(other.to_string()),
            })?;

            let declared = entry.size();
            let written = write_entry_stream(
                &job.target,
                &mut entry,
                declared,
                &mut |chunk| {
                    bytes.fetch_add(chunk, Ordering::Relaxed);
                },
                &|| stop.load(Ordering::Relaxed),
            );
            match written {
                Ok(_) => {}
                // 取消是主线程的意图，不算失败，直接收工
                Err(PlicoError::Cancelled) => return Ok(()),
                Err(err) => {
                    record_failure(failure, stop, err);
                    return Ok(());
                }
            }
            apply_metadata(&job.target, job.mode, job.mtime);
            if !job.attrs.is_empty() {
                crate::xattr::write(&job.target, &job.attrs);
            }
            files.fetch_add(1, Ordering::Relaxed);
            options.mark_done(&job.name);
        }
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

/// 规划阶段算好的一件事：把第 `idx` 条解到 `target`。执行阶段只看它。
struct Job {
    idx: usize,
    name: String,
    target: PathBuf,
    mode: Option<u32>,
    mtime: Option<i64>,
    /// 同包 `__MACOSX/._name` 里带的扩展属性，写完文件后按顺序贴上去
    attrs: Vec<(String, Vec<u8>)>,
}

/// `__MACOSX/a/b/._c.txt` → `a/b/c.txt`；不是 AppleDouble 记录就返回 None。
fn apple_double_target(name: &str) -> Option<String> {
    let rest = name.strip_prefix("__MACOSX/")?;
    let (dir, base) = match rest.rfind('/') {
        Some(at) => (&rest[..at + 1], &rest[at + 1..]),
        None => ("", rest),
    };
    let base = base.strip_prefix("._")?;
    Some(format!("{dir}{base}"))
}

/// 并行度：按 CPU 核数，但不为几条文件开一堆线程。
fn worker_count(jobs: usize) -> usize {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8);
    jobs.min(cpus).max(1)
}

/// 同一份 zip 里出现同名条目是合法的（少见但存在）。串行版本靠「先写一个，
/// 第二个再 stat 就能看到」自然处理；并行时两条会在同一瞬间都看不到对方，
/// 所以规划阶段就自己记一份占位表，按同样策略把后来的改掉。
fn claim(
    target: PathBuf,
    planned: &mut std::collections::HashSet<PathBuf>,
    policy: plico_core::ConflictPolicy,
) -> Option<PathBuf> {
    if planned.insert(target.clone()) {
        return Some(target);
    }
    match policy {
        plico_core::ConflictPolicy::Overwrite => Some(target),
        plico_core::ConflictPolicy::Skip => None,
        _ => {
            let mut candidate = plico_core::unique_path(&target);
            while !planned.insert(candidate.clone()) {
                candidate = plico_core::unique_path(&candidate);
            }
            Some(candidate)
        }
    }
}

/// 第一个错误说了算：后面的错误多半是它的连锁反应，报出去反而误导。
fn record_failure(slot: &Mutex<Option<PlicoError>>, stop: &AtomicBool, err: PlicoError) {
    stop.store(true, Ordering::Relaxed);
    if let Ok(mut guard) = slot.lock() {
        if guard.is_none() {
            *guard = Some(err);
        }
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
