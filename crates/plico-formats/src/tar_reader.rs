use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use plico_core::{
    apply_metadata, resolve_target, write_entry_stream, ArchiveInfo, ArchiveReader, DirStamps,
    Entry, ExtractOptions, ExtractReport, Format, PlicoError, Progress, Result,
};

/// tar 外层是否有压缩。枚举而不是 bool，加新编码器时只补分支。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    None,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
}

impl Layer {
    fn codec(self) -> Option<super::stream_reader::Codec> {
        match self {
            Layer::None => None,
            Layer::Gzip => Some(super::stream_reader::Codec::Gzip),
            Layer::Bzip2 => Some(super::stream_reader::Codec::Bzip2),
            Layer::Xz => Some(super::stream_reader::Codec::Xz),
            Layer::Zstd => Some(super::stream_reader::Codec::Zstd),
        }
    }

    fn format(self) -> Format {
        match self {
            Layer::None => Format::Tar,
            Layer::Gzip => Format::TarGz,
            Layer::Bzip2 => Format::TarBz2,
            Layer::Xz => Format::TarXz,
            Layer::Zstd => Format::TarZstd,
        }
    }
}

pub struct TarReader {
    path: PathBuf,
    layer: Layer,
    info: ArchiveInfo,
    entries: Vec<Entry>,
}

impl TarReader {
    pub fn open(path: &Path, layer: Layer) -> Result<Self> {
        let entries = Self::collect(path, layer)?;
        let format = layer.format();
        let mut info = ArchiveInfo::new(format, &entries);
        info.fill_compressed_from_archive(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
        Ok(Self {
            path: path.to_path_buf(),
            layer,
            info,
            entries,
        })
    }

    fn reader(&self) -> Result<Box<dyn Read>> {
        match self.layer.codec() {
            None => Ok(Box::new(File::open(&self.path)?)),
            Some(codec) => super::stream_reader::decoder(&self.path, codec),
        }
    }

    fn collect(path: &Path, layer: Layer) -> Result<Vec<Entry>> {
        let reader: Box<dyn Read> = match layer.codec() {
            None => Box::new(File::open(path)?),
            Some(codec) => super::stream_reader::decoder(path, codec)?,
        };
        let mut archive = tar::Archive::new(reader);
        let mut entries = Vec::new();

        for item in archive
            .entries()
            .map_err(|e| PlicoError::Corrupt(e.to_string()))?
        {
            let item = item.map_err(|e| PlicoError::Corrupt(e.to_string()))?;
            let header = item.header();
            let path = item
                .path()
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?
                .to_string_lossy()
                .to_string();
            if path.is_empty() {
                continue;
            }
            let is_dir = header.entry_type().is_dir();
            entries.push(Entry {
                path: path.trim_end_matches('/').to_string(),
                size: header.size().unwrap_or(0),
                compressed: 0,
                mtime: header.mtime().ok().map(|t| t as i64),
                mode: header.mode().ok(),
                is_dir,
                encrypted: false,
            });
        }
        Ok(entries)
    }

    /// 流式解压。tar 没有独立的中央目录，只能顺序过一遍条目流。
    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        // 与 zip 那条一致：任务一开始就被取消时不建目录、不落任何字节
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        let mut report = ExtractReport::default();
        let mut dirs = DirStamps::default();
        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path) && !options.is_done(&e.path))
            .count();
        let bytes_total = self.info.total_size;

        let reader = self.reader()?;
        let mut archive = tar::Archive::new(reader);

        for item in archive
            .entries()
            .map_err(|e| PlicoError::Corrupt(e.to_string()))?
        {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            let mut item = item.map_err(|e| PlicoError::Corrupt(e.to_string()))?;
            // header 借用的是 item，先把需要的字段取出来再放行可变借用
            let (entry_type, declared, mode, mtime) = {
                let header = item.header();
                (
                    header.entry_type(),
                    header.size().unwrap_or(0),
                    header.mode().ok(),
                    header.mtime().ok().map(|t| t as i64),
                )
            };
            let stamp_mode = if options.preserve_mode { mode } else { None };

            // pax 里的 `SCHILY.xattr.*` 就是打包时写进去的扩展属性，先收下来
            let mut attrs: Vec<(String, Vec<u8>)> = Vec::new();
            if options.keep_xattrs {
                if let Ok(Some(extensions)) = item.pax_extensions() {
                    for extension in extensions.flatten() {
                        let key = extension.key().unwrap_or_default();
                        if let Some(name) = key.strip_prefix("SCHILY.xattr.") {
                            attrs.push((name.to_string(), extension.value_bytes().to_vec()));
                        }
                    }
                }
            }

            // 符号链接、硬链接、设备文件一律不还原：解压场景里它们几乎只用于逃逸
            if entry_type.is_symlink() || entry_type.is_hard_link() || entry_type.is_block_special()
            {
                report.unsafe_entries += 1;
                continue;
            }

            let path = item
                .path()
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?
                .to_string_lossy()
                .trim_end_matches('/')
                .to_string();
            if path.is_empty() || !options.accepts(&path) {
                continue;
            }
            if !entry_type.is_dir() && options.is_done(&path) {
                report.skipped += 1;
                continue;
            }

            if entry_type.is_dir() {
                match resolve_target(
                    &options.dest,
                    &options.mapped(&path),
                    plico_core::ConflictPolicy::Overwrite,
                ) {
                    Ok(Some(dir)) => {
                        std::fs::create_dir_all(&dir)?;
                        dirs.add(dir, stamp_mode, mtime);
                    }
                    Ok(None) => report.skipped += 1,
                    Err(_) => report.unsafe_entries += 1,
                }
                continue;
            }

            let target = match options.target(&path) {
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

            write_entry_stream(
                &target,
                &mut item,
                declared,
                &mut |chunk| {
                    report.bytes += chunk;
                    on_progress(Progress {
                        files_done: report.files,
                        files_total,
                        bytes_done: report.bytes,
                        bytes_total,
                        current: path.clone(),
                    });
                },
                should_cancel,
            )?;

            apply_metadata(&target, stamp_mode, mtime);
            if !attrs.is_empty() {
                crate::xattr::write(&target, &attrs);
            }
            report.files += 1;
            options.mark_done(&path);
        }

        dirs.finish();
        Ok(report)
    }

    /// 校验：顺序读完所有条目数据，tar 本身没有 CRC，能读完且大小对得上就算过。
    pub fn verify(
        &self,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<u64> {
        let reader = self.reader()?;
        let mut archive = tar::Archive::new(reader);
        let files_total = self.entries.iter().filter(|e| !e.is_dir).count();
        let bytes_total = self.info.total_size;
        let mut bytes = 0u64;
        let mut files = 0usize;

        for item in archive
            .entries()
            .map_err(|e| PlicoError::Corrupt(e.to_string()))?
        {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            let mut item = item.map_err(|e| PlicoError::Corrupt(e.to_string()))?;
            if item.header().entry_type().is_dir() {
                continue;
            }
            let path = item
                .path()
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?
                .to_string_lossy()
                .to_string();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                if should_cancel() {
                    return Err(PlicoError::Cancelled);
                }
                let read = item.read(&mut buf).map_err(PlicoError::from)?;
                if read == 0 {
                    break;
                }
                bytes += read as u64;
                on_progress(Progress {
                    files_done: files,
                    files_total,
                    bytes_done: bytes,
                    bytes_total,
                    current: path.clone(),
                });
            }
            files += 1;
        }

        Ok(bytes)
    }
}

impl ArchiveReader for TarReader {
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
        let reader = self.reader()?;
        let mut archive = tar::Archive::new(reader);

        for item in archive
            .entries()
            .map_err(|e| PlicoError::Corrupt(e.to_string()))?
        {
            let mut item = item.map_err(|e| PlicoError::Corrupt(e.to_string()))?;
            let entry_path = item
                .path()
                .map_err(|e| PlicoError::Corrupt(e.to_string()))?
                .to_string_lossy()
                .trim_end_matches('/')
                .to_string();
            if entry_path != path {
                continue;
            }
            let mut buf = Vec::new();
            match limit {
                Some(max) => {
                    item.take(max as u64)
                        .read_to_end(&mut buf)
                        .map_err(PlicoError::from)?;
                }
                None => {
                    item.read_to_end(&mut buf).map_err(PlicoError::from)?;
                }
            }
            return Ok(buf);
        }
        Err(PlicoError::EntryNotFound(path.to_string()))
    }
}