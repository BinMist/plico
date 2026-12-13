use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use std::io::BufReader;

use bzip2::read::BzDecoder;
use flate2::read::MultiGzDecoder;
use plico_core::{
    apply_metadata, write_entry_stream, ArchiveInfo, ArchiveReader, Entry, ExtractOptions,
    ExtractReport, Format, PlicoError, Progress, Result,
};
use xz2::read::XzDecoder;

/// 单文件压缩流（`notes.txt.gz` 这类）。
///
/// 一个归档里恒等于一个条目，名字取压缩包去掉后缀；解压后的大小要解码到底才知道，
/// 所以 `size` 填 0 表示未知，进度条这时只显示已写字节数。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    /// LZMA-alone（`.lzma`），xz 的 `--format=lzma`
    Lzma,
    /// lzip（`.lz`）
    Lzip,
    /// Brotli（`.br`）
    Brotli,
    /// LZ4 帧格式（`.lz4`）
    Lz4,
}

impl Codec {
    pub fn format(self) -> Format {
        match self {
            Codec::Gzip => Format::Gzip,
            Codec::Bzip2 => Format::Bzip2,
            Codec::Xz => Format::Xz,
            Codec::Zstd => Format::Zstd,
            Codec::Lzma => Format::Lzma,
            Codec::Lzip => Format::Lzip,
            Codec::Brotli => Format::Brotli,
            Codec::Lz4 => Format::Lz4,
        }
    }

    fn suffixes(self) -> &'static [&'static str] {
        match self {
            Codec::Gzip => &["gz", "gzip"],
            Codec::Bzip2 => &["bz2", "bzip2"],
            Codec::Xz => &["xz"],
            Codec::Zstd => &["zst", "zstd"],
            Codec::Lzma => &["lzma"],
            Codec::Lzip => &["lz"],
            Codec::Brotli => &["br", "brotli"],
            Codec::Lz4 => &["lz4"],
        }
    }
}

pub struct StreamReader {
    path: PathBuf,
    codec: Codec,
    info: ArchiveInfo,
    entries: Vec<Entry>,
}

impl StreamReader {
    pub fn open(path: &Path, codec: Codec) -> Result<Self> {
        let name = inner_name(path, codec);
        // size 未知：填 0，GUI 显示为“—”，解压时进度按已写字节滚动
        let entries = vec![Entry::file(name, 0)];
        let mut info = ArchiveInfo::new(codec.format(), &entries);
        info.fill_compressed_from_archive(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
        Ok(Self {
            path: path.to_path_buf(),
            codec,
            info,
            entries,
        })
    }

    fn decoder(&self) -> Result<Box<dyn Read>> {
        decoder(&self.path, self.codec)
    }

    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        let mut report = ExtractReport::default();
        let entry = &self.entries[0];
        if !options.accepts(&entry.path) {
            return Ok(report);
        }
        let target = match options.target(&entry.path) {
            Ok(Some(target)) => target,
            Ok(None) => {
                report.skipped += 1;
                return Ok(report);
            }
            Err(_) => {
                report.unsafe_entries += 1;
                return Ok(report);
            }
        };

        let mut reader = self.decoder()?;
        let name = entry.path.clone();
        let result = write_entry_stream(
            &target,
            &mut reader,
            entry.size,
            &mut |chunk| {
                report.bytes += chunk;
                on_progress(Progress {
                    files_done: report.files,
                    files_total: 1,
                    bytes_done: report.bytes,
                    bytes_total: 0,
                    current: name.clone(),
                });
            },
            should_cancel,
        );
        // 解压流中途失败要报出去，不能吞掉
        result?;
        // gzip 头里带原始的修改时间，单文件解压能还原回去；其它编码器没这字段
        if self.codec == Codec::Gzip {
            apply_metadata(&target, None, gzip_mtime(&self.path));
        }
        report.files = 1;
        Ok(report)
    }

    pub fn verify(&self, should_cancel: &dyn Fn() -> bool) -> Result<u64> {
        let mut reader = self.decoder()?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut bytes = 0u64;
        loop {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            match reader.read(&mut buf) {
                Ok(0) => return Ok(bytes),
                Ok(n) => bytes += n as u64,
                Err(err) => return Err(PlicoError::Io(err)),
            }
        }
    }
}

impl ArchiveReader for StreamReader {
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
        _password: Option<&str>,
    ) -> Result<Vec<u8>> {
        if path != self.entries[0].path {
            return Err(PlicoError::EntryNotFound(path.to_string()));
        }
        let mut reader = self.decoder()?;
        let mut buf = Vec::new();
        match limit {
            Some(max) => reader.take(max as u64).read_to_end(&mut buf)?,
            None => reader.read_to_end(&mut buf)?,
        };
        Ok(buf)
    }
}

pub fn decoder(path: &Path, codec: Codec) -> Result<Box<dyn Read>> {
    let file = File::open(path)?;
    Ok(match codec {
        // 多成员 gz 在日志轮转里很常见，用 Multi 版本而不是只读第一段
        Codec::Gzip => Box::new(MultiGzDecoder::new(file)),
        Codec::Bzip2 => Box::new(BzDecoder::new(file)),
        Codec::Xz => Box::new(XzDecoder::new_multi_decoder(file)),
        Codec::Zstd => Box::new(
            zstd::stream::read::Decoder::new(file)
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?,
        ),
        // lzma-alone：13 字节头由 liblzma 的 alone 解码器自己吃
        Codec::Lzma => Box::new(
            xz2::read::XzDecoder::new_stream(
                file,
                xz2::stream::Stream::new_lzma_decoder(u64::MAX)
                    .map_err(|e| PlicoError::Corrupt(e.to_string()))?,
            ),
        ),
        // lzip 自带多成员处理，直接套 read::Read
        Codec::Lzip => Box::new(lzma_rust2::LzipReader::new(BufReader::new(file))),
        Codec::Brotli => Box::new(brotli::Decompressor::new(file, 64 * 1024)),
        Codec::Lz4 => Box::new(lz4_flex::frame::FrameDecoder::new(BufReader::new(file))),
    })
}

/// 解出来的第一块是不是 tar（用于把 `.tar.bz2` 这类复合格式挑出来）。
pub fn inner_is_tar(path: &Path, codec: Codec) -> bool {
    let Ok(mut reader) = decoder(path, codec) else {
        return false;
    };
    let mut head = [0u8; 512];
    match reader.read(&mut head) {
        Ok(n) if n >= 262 => &head[257..262] == b"ustar",
        _ => false,
    }
}

/// 去掉压缩后缀作为解压后的文件名。
fn inner_name(path: &Path, codec: Codec) -> String {
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "data".to_string());

    let lower = file_name.to_lowercase();
    for suffix in codec.suffixes() {
        if let Some(stem) = lower.strip_suffix(&format!(".{suffix}")) {
            if stem.is_empty() {
                break;
            }
            return file_name[..stem.len()].to_string();
        }
    }
    // `foo.tgz` 之类：没有对应后缀，退回加 `.out` 免得解出同名文件
    if codec == Codec::Gzip && lower.ends_with(".tgz") {
        return format!("{}.tar", &file_name[..file_name.len() - 4]);
    }
    format!("{file_name}.out")
}

/// 从 gzip 头里取 MTIME（偏移 4 起的 4 字节小端；0 表示未记录）。
///
/// 不解码，只读头 8 个字节——GzDecoder 不把 header 借给调用方，为这一个字段
/// 换解码器不值当。
fn gzip_mtime(path: &Path) -> Option<i64> {
    use std::io::Read as _;
    let mut head = [0u8; 8];
    let mut file = File::open(path).ok()?;
    file.read_exact(&mut head).ok()?;
    if head[0] != 0x1f || head[1] != 0x8b || head[2] != 0x08 {
        return None;
    }
    let secs = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    (secs != 0).then_some(secs as i64)
}
