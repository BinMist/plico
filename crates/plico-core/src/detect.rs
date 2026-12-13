use std::fmt;
use std::io::Read;
use std::path::Path;

/// 归档格式。复合格式（tar.gz 等）单独列出，因为它们的解压是两层的。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    SevenZip,
    Rar,
    Tar,
    Gzip,
    Bzip2,
    Xz,
    Zstd,
    /// LZMA-alone（`.lzma`），没有魔数，只能按扩展名认
    Lzma,
    /// lzip（`.lz`）：LZMA1 套一层自己的容器
    Lzip,
    /// Brotli（`.br`）：没有魔数，按扩展名认
    Brotli,
    /// LZ4 帧格式（`.lz4`）
    Lz4,
    /// ISO 9660 光盘映像，只读，解压交给 7zz
    Iso,
    TarGz,
    TarBz2,
    TarXz,
    TarZstd,
    Unknown,
}

impl Format {
    pub fn as_str(&self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::SevenZip => "7z",
            Format::Rar => "rar",
            Format::Tar => "tar",
            Format::Gzip => "gz",
            Format::Bzip2 => "bz2",
            Format::Xz => "xz",
            Format::Zstd => "zst",
            Format::Lzma => "lzma",
            Format::Lzip => "lz",
            Format::Brotli => "br",
            Format::Lz4 => "lz4",
            Format::Iso => "iso",
            Format::TarGz => "tar.gz",
            Format::TarBz2 => "tar.bz2",
            Format::TarXz => "tar.xz",
            Format::TarZstd => "tar.zst",
            Format::Unknown => "unknown",
        }
    }

    /// V1 是否具备读取能力。探测与读取分开，是为了让 GUI 能对
    /// 暂不支持的格式给出准确提示，而不是笼统地报“打开失败”。
    pub fn readable(&self) -> bool {
        !matches!(self, Format::Unknown)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 读文件头做魔数探测。优先魔数、扩展名只作为未知格式时的提示。
pub fn detect(path: &Path) -> Format {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Format::Unknown;
    };
    let mut head = [0u8; 512];
    let Ok(n) = file.read(&mut head) else {
        return Format::Unknown;
    };
    let head = &head[..n];

    // ISO 的 `CD001` 在 32 KB 之后，512 字节的头里看不到，单独再探一次
    if looks_like_iso(path) {
        return Format::Iso;
    }

    match_detected(detect_bytes(head), path)
}

/// ISO 9660：第 16 个扇区（32768）起 1 字节类型、接着 `CD001`。
fn looks_like_iso(path: &Path) -> bool {
    use std::io::{Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    if file.seek(SeekFrom::Start(32_769)).is_err() {
        return false;
    }
    let mut magic = [0u8; 5];
    if file.read_exact(&mut magic).is_err() {
        return false;
    }
    if &magic != b"CD001" {
        return false;
    }
    // 只有 `.iso` 才认：个别数据库文件也会在 32 KB 处撞上这几个字节
    path.extension()
        .map(|ext| {
            let ext = ext.to_string_lossy().to_lowercase();
            ext == "iso" || ext == "cdr" || ext == "udf"
        })
        .unwrap_or(false)
}

/// 纯字节探测，便于单测与流式场景（不落文件）。
pub fn detect_bytes(head: &[u8]) -> Format {
    if head.len() >= 4 && head.starts_with(b"PK\x03\x04") {
        return Format::Zip;
    }
    if head.len() >= 4 && head.starts_with(b"PK\x05\x06") {
        return Format::Zip; // 空归档
    }
    if head.len() >= 4 && head.starts_with(b"PK\x07\x08") {
        return Format::Zip; // 分卷标记
    }
    if head.len() >= 6 && head.starts_with(b"7z\xBC\xAF\x27\x1C") {
        return Format::SevenZip;
    }
    if head.len() >= 7 && head.starts_with(b"Rar!\x1a\x07") {
        return Format::Rar; // RAR4 与 RAR5 共用前缀
    }
    if head.len() >= 2 && head.starts_with(b"\x1f\x8b") {
        return Format::Gzip;
    }
    if head.len() >= 3 && head.starts_with(b"BZh") {
        return Format::Bzip2;
    }
    if head.len() >= 6 && head.starts_with(b"\xfd7zXZ\x00") {
        return Format::Xz;
    }
    if head.len() >= 4 && head.starts_with(b"\x28\xb5\x2f\xfd") {
        return Format::Zstd;
    }
    if head.len() >= 4 && head.starts_with(b"LZIP") {
        return Format::Lzip;
    }
    if head.len() >= 4 && head.starts_with(b"\x04\x22\x4d\x18") {
        return Format::Lz4;
    }
    if head.len() >= 262 && &head[257..262] == b"ustar" {
        return Format::Tar;
    }
    Format::Unknown
}

/// 复合格式细化：先看外层压缩，再看解出来的第一块是不是 tar。
///
/// bz2 / xz / zst 的复合格式判定留到 P1 接入对应解码器时补齐，
/// P0 阶段它们一律按单文件压缩流处理。
fn match_detected(format: Format, path: &Path) -> Format {
    // lzma / brotli 没有魔数，只能看扩展名；错认的代价只是解压时解码器报错
    if format == Format::Unknown {
        if let Some(ext) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) {
            match ext.as_str() {
                "lzma" => return Format::Lzma,
                "br" => return Format::Brotli,
                _ => {}
            }
        }
        return Format::Unknown;
    }
    match format {
        Format::Gzip if inner_is_tar(path) => Format::TarGz,
        other => other,
    }
}

fn inner_is_tar(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 512];
    match flate2::read::GzDecoder::new(file).read(&mut head) {
        Ok(n) if n >= 262 => &head[257..262] == b"ustar",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_zip_by_magic() {
        assert_eq!(detect_bytes(b"PK\x03\x04rest"), Format::Zip);
    }

    #[test]
    fn detects_empty_zip() {
        assert_eq!(detect_bytes(b"PK\x05\x06\x00\x00"), Format::Zip);
    }

    #[test]
    fn detects_7z() {
        assert_eq!(detect_bytes(b"7z\xBC\xAF\x27\x1C\x00\x04"), Format::SevenZip);
    }

    #[test]
    fn detects_rar_both_generations() {
        assert_eq!(detect_bytes(b"Rar!\x1a\x07\x00"), Format::Rar);
        assert_eq!(detect_bytes(b"Rar!\x1a\x07\x01\x00"), Format::Rar);
    }

    #[test]
    fn detects_compression_streams() {
        assert_eq!(detect_bytes(b"\x1f\x8b\x08"), Format::Gzip);
        assert_eq!(detect_bytes(b"BZh9"), Format::Bzip2);
        assert_eq!(detect_bytes(b"\xfd7zXZ\x00"), Format::Xz);
        assert_eq!(detect_bytes(b"\x28\xb5\x2f\xfd"), Format::Zstd);
    }

    #[test]
    fn detects_tar_ustar() {
        let mut buf = vec![0u8; 512];
        buf[257..262].copy_from_slice(b"ustar");
        assert_eq!(detect_bytes(&buf), Format::Tar);
    }

    #[test]
    fn plain_file_is_unknown() {
        assert_eq!(detect_bytes(b"just some text"), Format::Unknown);
    }
}