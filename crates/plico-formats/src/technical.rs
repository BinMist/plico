//! 「技术属性」：属性面板点开时才去问一次 `7zz l -slt`。
//!
//! 这些字段（压缩方法、固实、块数、头大小）纯 Rust 那套读取器拿不到，而
//! `7zz` 列目录的输出里现成就有。做成按需探测而不是随 `open` 走，是因为
//! 打开一个包时不该为几行说明多等一次进程启动。

use std::path::Path;

use serde::Serialize;

use crate::cli_list::{run, Output};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Technical {
    /// `LZMA2:24` / `Deflate` / `Store` 之类
    pub method: Option<String>,
    /// 固实压缩（7z 的 `-ms=on`）
    pub solid: Option<bool>,
    /// 数据块数量
    pub blocks: Option<u32>,
    /// 头/元数据占用
    pub headers_size: Option<u64>,
    /// LZMA 系的字典大小（`LZMA2:24` → 16 MiB）；其他方法拿不到
    pub dictionary: Option<u64>,
    /// 最大固实块（非固实时就是最大单个文件）
    pub block_size: Option<u64>,
    /// 每个块的大小，按块号顺序；面板只展示最大的一块，其余留给工具提示
    pub block_sizes: Vec<u64>,
    /// 有 CRC 的条目数
    pub crc_entries: usize,
    /// 参与统计的条目数（不含目录）
    pub entries: usize,
    /// 包含本卷在内的分卷数；1 表示单包
    pub volumes: usize,
    /// 归档文件本身在磁盘上的大小
    pub disk_bytes: u64,
    /// 第一条非目录条目的 CRC（7z / rar 的 `l -slt` 会写）
    pub first_crc: Option<String>,
    /// 第一条非目录条目的压缩方法，补 `method` 缺失的格式（zip）
    pub entry_method: Option<String>,
}

/// 探测失败不报错：属性面板只是少几行，不该因此打不开包。
pub fn probe(path: &Path, password: Option<&str>) -> Technical {
    let mut technical = Technical {
        disk_bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
        volumes: count_volumes(path),
        ..Technical::default()
    };

    let args = ["l", "-slt", &path.to_string_lossy()];
    let Ok(listed) = run(&args, password.filter(|v| !v.is_empty())) else {
        return technical;
    };
    if !listed.success {
        return technical;
    }
    read_from_listing(&listed, &mut technical);
    technical.block_size = technical.block_sizes.iter().copied().max();
    technical
}

/// 分卷的判法：`x.7z.001` 这类数字后缀，或 rar 的 `x.part1.rar`。
///
/// 不解析格式内部，只按命名数——分卷本来也是靠命名让解压器自己找下一卷的。
fn count_volumes(path: &Path) -> usize {
    let Some(parent) = path.parent() else {
        return 1;
    };
    let Some(name) = path.file_name().map(|s| s.to_string_lossy().to_string()) else {
        return 1;
    };
    let Some((base, style)) = volume_base(&name) else {
        return 1;
    };

    let Ok(entries) = std::fs::read_dir(parent) else {
        return 1;
    };
    let count = entries
        .flatten()
        .filter(|entry| {
            let candidate = entry.file_name().to_string_lossy().to_string();
            match volume_base(&candidate) {
                Some((other, other_style)) => other == base && other_style == style,
                None => false,
            }
        })
        .count();
    count.max(1)
}

/// 从文件名里剥出「基名 + 分卷样式」；不是分卷命名就返回 `None`。
///
/// 两种样式分开返回，避免 `a.zip.001` 与 `a.zip.part1.rar` 这种同名不同族被算到一起。
fn volume_base(name: &str) -> Option<(String, u8)> {
    // `x.7z.001`
    if let Some(position) = name.rfind('.') {
        let suffix = &name[position + 1..];
        if suffix.len() == 3 && suffix.chars().all(|c| c.is_ascii_digit()) {
            return Some((name[..position].to_string(), 0));
        }
    }
    // `x.part1.rar` / `x.part01.rar`
    let position = name.find(".part")?;
    let rest = &name[position + 5..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || !rest[digits.len()..].eq_ignore_ascii_case(".rar") {
        return None;
    }
    Some((name[..position].to_string(), 1))
}

/// `l -slt` 的结构：归档自身属性 → `----------` → 逐条条目 → `----------` → 汇总。
///
/// 所以「归档段」是第一个分隔符**之前**那段，不是之后。
fn read_from_listing(listed: &Output, technical: &mut Technical) {
    // 0 = 归档段，1 = 条目段，2 = 汇总（可以直接收工）
    let mut phase = 0;
    let mut entry: Option<EntryScan> = None;
    for line in listed.stdout.lines() {
        let line = line.trim_end();
        if line.starts_with("----------") {
            phase += 1;
            if phase >= 2 {
                break;
            }
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        if phase == 0 {
            match key {
                "Method" => {
                    technical.method = Some(value.to_string());
                    technical.dictionary = dictionary_of(value);
                }
                "Solid" => technical.solid = Some(value.trim() == "+"),
                "Blocks" => technical.blocks = value.trim().parse().ok(),
                "Headers Size" => technical.headers_size = value.trim().parse().ok(),
                _ => {}
            }
            continue;
        }
        // 条目段：`Path` 起一条，逐条累计 CRC 覆盖与块大小
        if key == "Path" {
            flush_entry(entry.take(), technical);
            entry = Some(EntryScan::default());
            continue;
        }
        let Some(scan) = entry.as_mut() else {
            continue;
        };
        match key {
            "Size" => scan.size = value.trim().parse().ok(),
            "CRC" => {
                let crc = value.trim();
                if crc.is_empty() {
                    scan.crc = None;
                } else {
                    scan.crc = Some(crc.to_string());
                    if technical.first_crc.is_none() {
                        technical.first_crc = Some(crc.to_string());
                    }
                }
            }
            "Method" => {
                let method = value.trim();
                if technical.entry_method.is_none() && !method.is_empty() {
                    technical.entry_method = Some(method.to_string());
                }
            }
            // 7z 的固实块序号；zip / tar 没有这个字段
            "Block" => scan.block = value.trim().parse().ok(),
            _ => {}
        }
    }
    flush_entry(entry, technical);
}

/// 逐条读取时的临时状态。
#[derive(Default)]
struct EntryScan {
    size: Option<u64>,
    crc: Option<String>,
    block: Option<u32>,
}

/// 收尾一条：目录条目（Size 0、无 CRC）不计入统计；文件累计 CRC 覆盖与所属块。
fn flush_entry(entry: Option<EntryScan>, technical: &mut Technical) {
    let Some(entry) = entry else {
        return;
    };
    let size = entry.size.unwrap_or(0);
    if entry.crc.is_none() && size == 0 {
        return;
    }
    technical.entries += 1;
    if entry.crc.is_some() {
        technical.crc_entries += 1;
    }
    match entry.block {
        Some(block) => {
            // 按块号累加：固实时一块里多个文件，非固实时一个文件一块，两种都能算
            let index = block as usize;
            if technical.block_sizes.len() <= index {
                technical.block_sizes.resize(index + 1, 0);
            }
            technical.block_sizes[index] += size;
        }
        None => technical.block_sizes.push(size),
    }
}

/// `LZMA2:24` / `LZMA:20` / `BCJ LZMA2:22` → 字典字节数；没有数字后缀就返回 `None`。
fn dictionary_of(method: &str) -> Option<u64> {
    let tail = method.rsplit(':').next()?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let power: u32 = digits.parse().ok()?;
    Some(1u64 << power)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_archive_section() {
        let listed = Output {
            success: true,
            stdout: [
                "",
                "Listing archive: s.7z",
                "",
                "--",
                "Path = s.7z",
                "Type = 7z",
                "Physical Size = 172",
                "Headers Size = 156",
                "Method = LZMA2:12",
                "Solid = +",
                "Blocks = 1",
                "",
                "----------",
                "Path = a.txt",
                "Size = 6",
                "CRC = 363A3020",
                "Encrypted = -",
                "Method = LZMA2:12",
                "Block = 0",
                "",
                "----------",
                "",
                "Path = a.txt",
                "Size = 6",
                "Packed Size = 16",
                "",
                "----------",
                "",
            ]
            .join("\n"),
            stderr: String::new(),
        };
        let mut technical = Technical::default();
        read_from_listing(&listed, &mut technical);
        assert_eq!(technical.method.as_deref(), Some("LZMA2:12"));
        assert_eq!(technical.solid, Some(true));
        assert_eq!(technical.blocks, Some(1));
        assert_eq!(technical.headers_size, Some(156));
        assert_eq!(technical.first_crc.as_deref(), Some("363A3020"));
        assert_eq!(technical.dictionary, Some(4096));
        assert_eq!(technical.entries, 1);
        assert_eq!(technical.crc_entries, 1);
        assert_eq!(technical.block_sizes, vec![6]);
    }

    #[test]
    fn sums_solid_blocks_and_skips_directories() {
        let listed = Output {
            success: true,
            stdout: [
                "Path = s.7z",
                "Method = LZMA2:20",
                "Solid = +",
                "Blocks = 2",
                "----------",
                "Path = src",
                "Size = 0",
                "CRC = ",
                "Block = ",
                "",
                "Path = src/a.bin",
                "Size = 300",
                "CRC = AAAA0001",
                "Method = LZMA2:20",
                "Block = 0",
                "",
                "Path = src/b.bin",
                "Size = 200",
                "CRC = AAAA0002",
                "Method = LZMA2:20",
                "Block = 0",
                "",
                "Path = src/c.bin",
                "Size = 50",
                "CRC = ",
                "Method = LZMA2:20",
                "Block = 1",
                "",
                "----------",
            ]
            .join("\n"),
            stderr: String::new(),
        };
        let mut technical = Technical::default();
        read_from_listing(&listed, &mut technical);
        // 目录不算文件，所以是 3 条
        assert_eq!(technical.entries, 3);
        // 只有两条有 CRC
        assert_eq!(technical.crc_entries, 2);
        assert_eq!(technical.block_sizes, vec![500, 50]);
        assert_eq!(technical.dictionary, Some(1 << 20));
    }

    #[test]
    fn dictionary_only_for_lzma_families() {
        assert_eq!(dictionary_of("LZMA2:24"), Some(16 * 1024 * 1024));
        assert_eq!(dictionary_of("BCJ LZMA2:22"), Some(4 * 1024 * 1024));
        assert_eq!(dictionary_of("Deflate"), None);
        assert_eq!(dictionary_of("Store"), None);
        assert_eq!(dictionary_of("Deflate64"), None);
    }
}