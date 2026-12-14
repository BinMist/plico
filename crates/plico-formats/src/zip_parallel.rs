//! zip 写入的并行版本：先并行压缩，再按顺序写头部与中央目录。
//!
//! 为什么不能边压边写：zip 的 local header 在数据前面，而 header 里要写
//! CRC 与压缩后大小——串行版本是「先占位、写完再回填」或者靠 data descriptor。
//! 并行时顺序不确定，所以分两段：
//!
//! 1. 每个条目独立压缩到 spool（小条目放内存、大条目落临时文件），同时算 CRC；
//! 2. 按原顺序把 local header + 压缩数据写出去，最后写中央目录与 EOCD。
//!
//! 加密（AES-256）与 level=0 的路径不在这里：前者要靠 `zip` crate 的状态机，
//! 后者本来就是直接拷字节，留在 `create.rs` 里串行处理。

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

use plico_core::{PlicoError, Progress, Result};

use crate::create::CreateReport;
use crate::zip_time::unix_to_dos_pair;

/// 单个条目在压缩前用到的元信息。
pub struct EntrySpec {
    pub name: String,
    pub source: PathBuf,
    /// 有些条目不是磁盘上的文件，而是现算出来的字节（`__MACOSX/._xxx` 这类
    /// 元数据记录）。有值时就忽略 `source`，直接压这块内存。
    pub data: Option<Vec<u8>>,
    pub mode: u32,
    pub mtime: Option<i64>,
    pub is_dir: bool,
    /// 这条是元数据（`__MACOSX` 记录），不是用户要的条目：进度里的文件数不算它
    pub is_metadata: bool,
}

/// 超过这个大小就落临时文件，避免几个大文件把内存吃满
const MEMORY_LIMIT: u64 = 16 * 1024 * 1024;

const CHUNK: usize = 256 * 1024;

/// 压缩好的条目数据：小条目留内存，大条目落盘
enum Spool {
    Mem(Vec<u8>),
    Temp { path: PathBuf, len: u64 },
}

impl Spool {
    fn temp() -> io::Result<Spool> {
        let path = std::env::temp_dir().join(format!(
            "plico-zip-spool-{}-{}.bin",
            std::process::id(),
            unique_counter()
        ));
        Ok(Spool::Temp { path, len: 0 })
    }

    fn len(&self) -> u64 {
        match self {
            Spool::Mem(bytes) => bytes.len() as u64,
            Spool::Temp { len, .. } => *len,
        }
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        if let Spool::Temp { path, .. } = self {
            let _ = std::fs::remove_file(path);
        }
    }
}

static SPOOL_SEQ: AtomicUsize = AtomicUsize::new(0);

fn unique_counter() -> usize {
    SPOOL_SEQ.fetch_add(1, Ordering::Relaxed)
}

/// 写入 spool 的 `Write`：内存版直接追加，临时文件版写到打开的文件句柄
struct SpoolWriter {
    spool: Spool,
    file: Option<File>,
}

impl SpoolWriter {
    fn new(use_temp: bool) -> io::Result<SpoolWriter> {
        if use_temp {
            let spool = Spool::temp()?;
            let path = match &spool {
                Spool::Temp { path, .. } => path.clone(),
                _ => unreachable!(),
            };
            let file = OpenOptions::new().write(true).create(true).truncate(true).open(path)?;
            Ok(SpoolWriter {
                spool,
                file: Some(file),
            })
        } else {
            Ok(SpoolWriter {
                spool: Spool::Mem(Vec::new()),
                file: None,
            })
        }
    }

    fn finish(mut self) -> io::Result<Spool> {
        if let Some(file) = self.file.take() {
            // 不 fsync：spool 是同一个进程马上要读回的临时数据，落不落盘无所谓，
            // 反而会把上百 MB 脏页同步刷下去（实测一次多花 15 s）
            let len = file.metadata()?.len();
            drop(file);
            if let Spool::Temp { len: slot, .. } = &mut self.spool {
                *slot = len;
            }
        }
        Ok(std::mem::replace(&mut self.spool, Spool::Mem(Vec::new())))
    }
}

impl Write for SpoolWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match (&mut self.spool, &mut self.file) {
            (Spool::Mem(bytes), _) => {
                bytes.extend_from_slice(buf);
                Ok(buf.len())
            }
            (Spool::Temp { .. }, Some(file)) => file.write(buf),
            (Spool::Temp { .. }, None) => Err(io::Error::other("spool 文件没打开")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match (&mut self.spool, &mut self.file) {
            (_, Some(file)) => file.flush(),
            _ => Ok(()),
        }
    }
}

/// 一个条目的压缩结果
struct Done {
    index: usize,
    name: String,
    is_dir: bool,
    mode: u32,
    mtime: Option<i64>,
    crc: u32,
    size: u64,
    /// 0 = stored，8 = deflate；跟着数据一起记下来，写头时不能再改
    method: u16,
    /// AES-256（WinZip AE-2）：方法字段写 99，压缩后大小含 salt/校验值/认证码
    encrypted: bool,
    compressed: Spool,
}

/// 并行压缩 + 顺序写入。`entries` 的顺序就是归档里的顺序。
pub fn write_parallel(
    archive: &Path,
    entries: &[EntrySpec],
    level: u32,
    threads: Option<u32>,
    password: Option<&str>,
    files_total: usize,
    bytes_total: u64,
    report: &mut CreateReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    // 用户指定了就按他的来（上限 64，够用了）；没指定按核数，最多 8 个
    let threads = match threads {
        Some(n) if n > 0 => (n as usize).min(64),
        _ => std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(8)
            .max(1),
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let bytes_done = Arc::new(AtomicU64::new(0));
    let files_done = Arc::new(AtomicUsize::new(0));
    let next = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel::<std::result::Result<Done, String>>();

    let mut done: Vec<Option<Done>> = (0..entries.len()).map(|_| None).collect();

    std::thread::scope(|scope| {
        for _ in 0..threads {
            let cancel = Arc::clone(&cancel);
            let bytes_done = Arc::clone(&bytes_done);
            let files_done = Arc::clone(&files_done);
            let next = Arc::clone(&next);
            let tx = tx.clone();
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= entries.len() {
                    break;
                }
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let entry = &entries[index];
                let result = compress_entry(entry, index, level, password, &bytes_done, &cancel);
                if result.is_ok() {
                    if !entries[index].is_metadata && !entries[index].is_dir {
                        files_done.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if tx.send(result).is_err() {
                    break;
                }
            });
        }
        drop(tx);

        // 主线程负责报进度、盯取消：压缩期间每 80 ms 刷一次
        let mut last = std::time::Instant::now();
        let mut received = 0usize;
        let mut latest_name = String::new();
        while received < entries.len() {
            if should_cancel() {
                cancel.store(true, Ordering::Relaxed);
            }
            match rx.recv_timeout(std::time::Duration::from_millis(80)) {
                Ok(Ok(item)) => {
                    received += 1;
                    let index = item.index;
                    latest_name = item.name.clone();
                    done[index] = Some(item);
                }
                Ok(Err(reason)) => {
                    cancel.store(true, Ordering::Relaxed);
                    return Err(PlicoError::Other(reason));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if last.elapsed() >= std::time::Duration::from_millis(80) {
                        last = std::time::Instant::now();
                        on_progress(Progress {
                            files_done: files_done.load(Ordering::Relaxed),
                            files_total, // 真实文件数，元数据条目不计
                            bytes_done: bytes_done.load(Ordering::Relaxed),
                            bytes_total,
                            current: latest_name.clone(),
                        });
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    // 取消时 worker 提前退出、通道随之断开，别报成崩溃
                    if cancel.load(Ordering::Relaxed) || should_cancel() {
                        return Err(PlicoError::Cancelled);
                    }
                    return Err(PlicoError::Other("压缩线程意外退出".to_string()));
                }
            }
        }

        if cancel.load(Ordering::Relaxed) || should_cancel() {
            return Err(PlicoError::Cancelled);
        }

        // 第二段：按顺序写
        write_archive(archive, &done, &cancel, should_cancel)?;

        Ok::<(), PlicoError>(())
    })?;

    report.files = files_total;
    report.bytes = bytes_done.load(Ordering::Relaxed);
    let finished = report.clone();
    on_progress(Progress {
        files_done: files_total,
        files_total,
        bytes_done: bytes_total.max(finished.bytes),
        bytes_total: bytes_total.max(finished.bytes),
        current: String::new(),
    });
    Ok(finished)
}

fn compress_entry(
    entry: &EntrySpec,
    index: usize,
    level: u32,
    password: Option<&str>,
    bytes_done: &AtomicU64,
    cancel: &AtomicBool,
) -> std::result::Result<Done, String> {
    if entry.is_dir {
        return Ok(Done {
            index,
            name: entry.name.clone(),
            is_dir: true,
            mode: entry.mode,
            mtime: entry.mtime,
            crc: 0,
            size: 0,
            method: 0,
            encrypted: false,
            compressed: Spool::Mem(Vec::new()),
        });
    }

    if let Some(bytes) = &entry.data {
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(bytes);
        let mut spool = SpoolWriter::new(bytes.len() as u64 > MEMORY_LIMIT)
            .map_err(|e| format!("建临时文件失败：{e}"))?;
        // 元数据条目和普通条目走同一条加密链：标签属于隐私，不能漏在明文里
        let sink = match password {
            Some(pw) => {
                let salt =
                    crate::zip_aes::random_salt().map_err(|e| format!("取随机 salt 失败：{e}"))?;
                let keys = crate::zip_aes::derive(pw.as_bytes(), &salt);
                spool.write_all(&salt).map_err(|e| e.to_string())?;
                spool.write_all(&keys.verify).map_err(|e| e.to_string())?;
                Sink::Aes(crate::zip_aes::AesWriter::new(spool, &keys))
            }
            None => Sink::Plain(spool),
        };
        let mut sink = sink;
        if level == 0 {
            sink.write_all(bytes).map_err(|e| e.to_string())?;
        } else {
            let mut encoder = flate2::write::DeflateEncoder::new(
                sink,
                flate2::Compression::new(level.clamp(1, 8)),
            );
            encoder.write_all(bytes).map_err(|e| e.to_string())?;
            sink = encoder.finish().map_err(|e| e.to_string())?;
        }
        let spool = sink.finish().map_err(|e| e.to_string())?;
        return Ok(Done {
            index,
            name: entry.name.clone(),
            is_dir: false,
            mode: entry.mode,
            mtime: entry.mtime,
            crc: hasher.finalize(),
            size: bytes.len() as u64,
            method: if level == 0 { 0 } else { 8 },
            encrypted: password.is_some(),
            compressed: spool,
        });
    }

    let file = File::open(&entry.source).map_err(|e| format!("{}: {e}", entry.name))?;
    let hint = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut spool = SpoolWriter::new(hint > MEMORY_LIMIT)
        .map_err(|e| format!("建临时文件失败：{e}"))?;

    // 加密时先把 salt 与口令校验值写进 spool，后面接着就是密文与认证码——
    // 和 WinZip AE-2 要求的「salt + 校验值 + 密文 + 认证码」顺序一致
    let sink = match password {
        Some(pw) => {
            let salt = crate::zip_aes::random_salt().map_err(|e| format!("取随机 salt 失败：{e}"))?;
            let keys = crate::zip_aes::derive(pw.as_bytes(), &salt);
            spool.write_all(&salt).map_err(|e| e.to_string())?;
            spool.write_all(&keys.verify).map_err(|e| e.to_string())?;
            Sink::Aes(crate::zip_aes::AesWriter::new(spool, &keys))
        }
        None => Sink::Plain(spool),
    };

    let mut hasher = crc32fast::Hasher::new();
    let reader = io::BufReader::with_capacity(CHUNK, file);
    let (size, compressed) = if level == 0 {
        let mut sink = sink;
        let total = pump(reader, &mut sink, &mut hasher, bytes_done, cancel)
            .map_err(|e| e.to_string())?;
        let spool = sink.finish().map_err(|e| e.to_string())?;
        (total, spool)
    } else {
        // 夹到 8：flate2 走 zlib-rs 后端时 level 9 反而比 8 差 1.8%
        // （实测 80 MB 文本：lv7/8 = 50.59 MB，lv9 = 51.55 MB），
        // 所以「极限」也按 8 跑，别让用户选了最高档反而更大
        let mut encoder = flate2::write::DeflateEncoder::new(
            sink,
            flate2::Compression::new(level.clamp(1, 8)),
        );
        let total = pump(reader, &mut encoder, &mut hasher, bytes_done, cancel)
            .map_err(|e| e.to_string())?;
        let sink = encoder.finish().map_err(|e| e.to_string())?;
        let spool = sink.finish().map_err(|e| e.to_string())?;
        (total, spool)
    };

    Ok(Done {
        index,
        name: entry.name.clone(),
        is_dir: false,
        mode: entry.mode,
        mtime: entry.mtime,
        crc: hasher.finalize(),
        size,
        method: if level == 0 { 0 } else { 8 },
        encrypted: password.is_some(),
        compressed,
    })
}

/// 压缩链的末端：可能是裸 spool，也可能外面套了一层 AES
enum Sink {
    Plain(SpoolWriter),
    Aes(crate::zip_aes::AesWriter<SpoolWriter>),
}

impl Sink {
    /// 收尾：AES 先把 10 字节认证码写进 spool，再交还 spool
    fn finish(self) -> io::Result<Spool> {
        match self {
            Sink::Plain(writer) => writer.finish(),
            Sink::Aes(writer) => {
                let (writer, _cipher_len) = writer.finish()?;
                writer.finish()
            }
        }
    }
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Sink::Plain(writer) => writer.write(buf),
            Sink::Aes(writer) => writer.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Sink::Plain(writer) => writer.flush(),
            Sink::Aes(writer) => writer.flush(),
        }
    }
}

/// 把源数据灌进压缩链，同时算 CRC、累进度、看取消
fn pump<R: Read, W: Write>(
    mut reader: R,
    sink: &mut W,
    hasher: &mut crc32fast::Hasher,
    bytes_done: &AtomicU64,
    cancel: &AtomicBool,
) -> io::Result<u64> {
    let mut buf = vec![0u8; CHUNK];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("已取消"));
        }
        let read = reader.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        sink.write_all(&buf[..read])?;
        total += read as u64;
        bytes_done.fetch_add(read as u64, Ordering::Relaxed);
    }
    Ok(total)
}


/// AES 条目的真实压缩方法；不加密时返回 `None`
fn aes_actual_method(encrypted: bool, method: u16) -> Option<u16> {
    if encrypted {
        Some(method)
    } else {
        None
    }
}

/// WinZip AES 的 0x9901 extra：版本(AE-2) + "AE" + 密钥强度(3 = 256 位) + 真实方法
fn push_aes_extra(extra: &mut Vec<u8>, actual_method: u16) {
    extra.extend_from_slice(&0x9901u16.to_le_bytes());
    extra.extend_from_slice(&7u16.to_le_bytes());
    extra.extend_from_slice(&2u16.to_le_bytes()); // 2 = AE-2
    extra.extend_from_slice(b"AE");
    extra.push(3); // AES-256
    extra.extend_from_slice(&actual_method.to_le_bytes());
}

/// 加密条目头里方法字段写 99（WinZip AES 的约定），真实方法在 extra 里
fn stored_method(encrypted: bool, method: u16) -> u16 {
    if encrypted {
        99
    } else {
        method
    }
}

/// 头里要的版本号：AES 要求 51，zip64 要求 45
fn version_needed(encrypted: bool, big: bool) -> u16 {
    if encrypted {
        51
    } else if big {
        45
    } else {
        20
    }
}

/// AE-2 不校验 CRC，字段必须写 0（写了反而被部分工具当成损坏）
fn header_crc(encrypted: bool, crc: u32) -> u32 {
    if encrypted {
        0
    } else {
        crc
    }
}

fn flags(encrypted: bool) -> u16 {
    if encrypted {
        FLAG_UTF8 | 0x0001
    } else {
        FLAG_UTF8
    }
}

/// zip 记录里用到的常量
const SIG_LOCAL: u32 = 0x0403_4b50;
const SIG_CD: u32 = 0x0201_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const FLAG_UTF8: u16 = 0x0800;
const U32_MAX: u64 = 0xFFFF_FFFF;

fn write_archive(
    archive: &Path,
    done: &[Option<Done>],
    cancel: &AtomicBool,
    should_cancel: &dyn Fn() -> bool,
) -> Result<()> {
    // 真造一个 >4 GiB 的语料太贵（本机磁盘也不够），测试时用这个开关把每条
    // 记录都按 zip64 写一遍，覆盖「扩展字段 + 中央目录 64 位偏移 + zip64 EOCD」
    // 这条链路。生产环境不设这个变量，行为与之前一致。
    let force_zip64 = std::env::var_os("PLICO_FORCE_ZIP64").is_some();
    let file = File::create(archive)?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    let mut offset = 0u64;
    let mut central: Vec<CdRecord> = Vec::with_capacity(done.len());

    for item in done.iter().flatten() {
        if cancel.load(Ordering::Relaxed) || should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        let local_offset = offset;
        let name_bytes = item.name.as_bytes();
        let (time, date): (u16, u16) = item
            .mtime
            .and_then(unix_to_dos_pair)
            .unwrap_or((0, 0x0021)); // 1980-01-01，和 zip crate 的默认值一致
        let csize = item.compressed.len();
        let big = force_zip64
            || item.size >= U32_MAX
            || csize >= U32_MAX
            || local_offset >= U32_MAX;

        // --- local file header ---
        let mut extra: Vec<u8> = Vec::new();
        if let Some(actual) = aes_actual_method(item.encrypted, item.method) {
            push_aes_extra(&mut extra, actual);
        }
        if big {
            // zip64：本条目的大小与偏移都要用 64 位版本，先占位再填
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&16u16.to_le_bytes());
            extra.extend_from_slice(&item.size.to_le_bytes());
            extra.extend_from_slice(&csize.to_le_bytes());
        }

        let mut header = Vec::with_capacity(64 + name_bytes.len() + extra.len());
        header.extend_from_slice(&SIG_LOCAL.to_le_bytes());
        header.extend_from_slice(&version_needed(item.encrypted, big).to_le_bytes());
        header.extend_from_slice(&flags(item.encrypted).to_le_bytes());
        header.extend_from_slice(&stored_method(item.encrypted, item.method).to_le_bytes());
        header.extend_from_slice(&time.to_le_bytes());
        header.extend_from_slice(&date.to_le_bytes());
        header.extend_from_slice(&header_crc(item.encrypted, item.crc).to_le_bytes());
        header.extend_from_slice(&(if big { U32_MAX as u32 } else { csize as u32 }).to_le_bytes());
        header.extend_from_slice(&(if big { U32_MAX as u32 } else { item.size as u32 }).to_le_bytes());
        header.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        header.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        header.extend_from_slice(name_bytes);
        header.extend_from_slice(&extra);
        out.write_all(&header)?;
        offset += header.len() as u64;

        // --- data ---
        match &item.compressed {
            Spool::Mem(bytes) => out.write_all(bytes)?,
            Spool::Temp { path, .. } => {
                let mut source = File::open(path)?;
                io::copy(&mut source, &mut out)?;
            }
        }
        offset += csize;

        central.push(CdRecord {
            name: item.name.clone(),
            is_dir: item.is_dir,
            mode: item.mode,
            method: item.method,
            encrypted: item.encrypted,
            time,
            date,
            crc: item.crc,
            size: item.size,
            csize,
            local_offset,
        });
    }

    // --- central directory ---
    let cd_start = offset;
    let mut cd_size = 0u64;
    for record in &central {
        let name_bytes = record.name.as_bytes();
        let big = record.size >= U32_MAX
            || record.csize >= U32_MAX
            || record.local_offset >= U32_MAX;

        let mut extra: Vec<u8> = Vec::new();
        if let Some(actual) = aes_actual_method(record.encrypted, record.method) {
            push_aes_extra(&mut extra, actual);
        }
        if big {
            extra.extend_from_slice(&0x0001u16.to_le_bytes());
            extra.extend_from_slice(&24u16.to_le_bytes());
            extra.extend_from_slice(&record.size.to_le_bytes());
            extra.extend_from_slice(&record.csize.to_le_bytes());
            extra.extend_from_slice(&record.local_offset.to_le_bytes());
        }

        let mut entry = Vec::with_capacity(80 + name_bytes.len() + extra.len());
        entry.extend_from_slice(&SIG_CD.to_le_bytes());
        entry.extend_from_slice(&((3u16 << 8) | 45).to_le_bytes()); // made by: unix
        entry.extend_from_slice(&version_needed(record.encrypted, big).to_le_bytes());
        entry.extend_from_slice(&flags(record.encrypted).to_le_bytes());
        entry.extend_from_slice(&stored_method(record.encrypted, record.method).to_le_bytes());
        entry.extend_from_slice(&record.time.to_le_bytes());
        entry.extend_from_slice(&record.date.to_le_bytes());
        entry.extend_from_slice(&header_crc(record.encrypted, record.crc).to_le_bytes());
        entry.extend_from_slice(&(if big { U32_MAX as u32 } else { record.csize as u32 }).to_le_bytes());
        entry.extend_from_slice(&(if big { U32_MAX as u32 } else { record.size as u32 }).to_le_bytes());
        entry.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        entry.extend_from_slice(&(extra.len() as u16).to_le_bytes()); // extra len
        entry.extend_from_slice(&0u16.to_le_bytes()); // comment len
        entry.extend_from_slice(&0u16.to_le_bytes()); // disk start
        entry.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        let mut external: u32 = (record.mode & 0xFFFF) << 16;
        if record.is_dir {
            external |= 0x10;
        }
        entry.extend_from_slice(&external.to_le_bytes());
        entry.extend_from_slice(&(if big { U32_MAX as u32 } else { record.local_offset as u32 }).to_le_bytes());
        entry.extend_from_slice(name_bytes);
        entry.extend_from_slice(&extra);
        out.write_all(&entry)?;
        cd_size += entry.len() as u64;
    }
    offset += cd_size;

    // --- EOCD（超过上限时补 zip64 版本）---
    let count = central.len() as u64;
    let needs_zip64 =
        force_zip64 || count >= 0xFFFF || cd_start >= U32_MAX || cd_size >= U32_MAX;
    if needs_zip64 {
        let zip64_offset = offset;
        out.write_all(&SIG_ZIP64_EOCD.to_le_bytes())?;
        out.write_all(&44u64.to_le_bytes())?; // size of remainder
        out.write_all(&((3u16 << 8) | 45).to_le_bytes())?;
        out.write_all(&45u16.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
        out.write_all(&count.to_le_bytes())?;
        out.write_all(&count.to_le_bytes())?;
        out.write_all(&cd_size.to_le_bytes())?;
        out.write_all(&cd_start.to_le_bytes())?;

        out.write_all(&SIG_ZIP64_LOCATOR.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
        out.write_all(&zip64_offset.to_le_bytes())?;
        out.write_all(&1u32.to_le_bytes())?;
    }

    let mut eocd = Vec::with_capacity(22);
    eocd.extend_from_slice(&SIG_EOCD.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes());
    eocd.extend_from_slice(&((count.min(0xFFFF)) as u16).to_le_bytes());
    eocd.extend_from_slice(&((count.min(0xFFFF)) as u16).to_le_bytes());
    eocd.extend_from_slice(&((cd_size.min(U32_MAX)) as u32).to_le_bytes());
    eocd.extend_from_slice(&((cd_start.min(U32_MAX)) as u32).to_le_bytes());
    eocd.extend_from_slice(&0u16.to_le_bytes());
    out.write_all(&eocd)?;
    out.flush()?;
    Ok(())
}

struct CdRecord {
    name: String,
    is_dir: bool,
    mode: u32,
    method: u16,
    encrypted: bool,
    time: u16,
    date: u16,
    crc: u32,
    size: u64,
    csize: u64,
    local_offset: u64,
}