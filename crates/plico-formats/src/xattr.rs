//! macOS 扩展属性（xattr）的读写，以及把它们封进归档用的 AppleDouble。
//!
//! 为什么需要这一层：Finder 彩色标签、下载来源标记、资源叉，在 macOS 上都存在
//! xattr 里，文件内容里根本没有。zip / tar 这两个格式本身不带这个字段，macOS 圈子
//! 里的通行做法是给每个带元数据的文件配一条 `__MACOSX/…/._name` 的 AppleDouble
//! 记录（归档实用工具、ditto、bsdtar 都是这么干的）。
//!
//! 这里只做「读文件上的 xattr」和「把 xattr 列表封成 AppleDouble / 解回来」，
//! 具体的归档读写由各格式模块接。7z 和 RAR 没有放这些数据的地方，不参与。

use std::path::Path;

/// 读一个路径上的全部扩展属性。非 macOS、或文件压根没有属性时返回空。
#[cfg(target_os = "macos")]
pub fn read(path: &Path) -> Vec<(String, Vec<u8>)> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    unsafe {
        let size = libc::listxattr(cpath.as_ptr(), std::ptr::null_mut(), 0, 0);
        if size <= 0 {
            return out;
        }
        let mut names = vec![0u8; size as usize];
        let size = libc::listxattr(cpath.as_ptr(), names.as_mut_ptr() as *mut _, names.len(), 0);
        if size <= 0 {
            return out;
        }
        names.truncate(size as usize);
        for name in names.split(|byte| *byte == 0).filter(|n| !n.is_empty()) {
            let Ok(name_c) = CString::new(name) else {
                continue;
            };
            let vlen = libc::getxattr(
                cpath.as_ptr(),
                name_c.as_ptr(),
                std::ptr::null_mut(),
                0,
                0,
                0,
            );
            if vlen < 0 {
                continue;
            }
            let mut value = vec![0u8; vlen as usize];
            let vlen = libc::getxattr(
                cpath.as_ptr(),
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut _,
                value.len(),
                0,
                0,
            );
            if vlen < 0 {
                continue;
            }
            value.truncate(vlen as usize);
            out.push((String::from_utf8_lossy(name).to_string(), value));
        }
    }
    out
}

#[cfg(not(target_os = "macos"))]
pub fn read(_path: &Path) -> Vec<(String, Vec<u8>)> {
    Vec::new()
}

/// 把属性写回文件。返回真正写成功的条数；失败的单条直接跳过，
/// 不因为一个奇怪属性把整次解压判死。
#[cfg(target_os = "macos")]
pub fn write(path: &Path, attrs: &[(String, Vec<u8>)]) -> usize {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) else {
        return 0;
    };
    let mut done = 0;
    for (name, value) in attrs {
        let Ok(cname) = CString::new(name.as_str()) else {
            continue;
        };
        let rc = unsafe {
            libc::setxattr(
                cpath.as_ptr(),
                cname.as_ptr(),
                value.as_ptr() as *const _,
                value.len(),
                0,
                0,
            )
        };
        if rc == 0 {
            done += 1;
        }
    }
    done
}

#[cfg(not(target_os = "macos"))]
pub fn write(_path: &Path, _attrs: &[(String, Vec<u8>)]) -> usize {
    0
}

/// AppleDouble 里放 xattr 的那条记录号（对应 FinderInfo 块）。
const ENTRY_FINDER_INFO: u32 = 9;
/// 资源叉那条记录号；macOS 也把它当一条特殊 xattr 暴露出来。
const ENTRY_RESOURCE_FORK: u32 = 2;
const RESOURCE_FORK_NAME: &str = "com.apple.ResourceFork";
const MAGIC: u32 = 0x0005_1607;
const VERSION: u32 = 0x0002_0000;
const ATTR_MAGIC: &[u8; 4] = b"ATTR";

/// 把属性列表封成一份 `. _name` 的 AppleDouble 内容（大端）。
///
/// 布局是照 `ditto -c -k --sequesterRsrc` 的产物逐字节对出来的，
/// 对本仓样例（两条属性）能与之完全一致：
///
/// ```text
/// 00  magic 0x00051607 | version 0x00020000 | 16B filler | u16 条目数(2)
/// 1a  条目表：(u32 id, u32 偏移, u32 长度) × 2
///     id=9 指向下面的块；id=2 是空的资源叉条目（偏移=文件末尾，长度 0）
/// 32  id=9 的块：32B FinderInfo + 2B 保留 + "ATTR" 块
/// ```
///
/// ATTR 块：magic / 调试标记 / **整份记录总长** / **值区绝对偏移** /
/// 值区长度 / 12B 保留 / u32 属性条数 / 每条
/// (u32 值偏移, u32 值长度, 1B 保留, u16 名字长度, 名字+NUL) 按 4 字节对齐。
///
/// 两个容易踩的点：偏移全是「从文件开头算」的绝对值；名字长度**含结尾 NUL**。
/// 这两处写错时 ditto 会把 `._name` 当成普通文件解出来并报 `File exists`，
/// 属性一个都不会还原。
pub fn build_apple_double(attrs: &[(String, Vec<u8>)]) -> Vec<u8> {
    // 偏移一律写成「从整份 AppleDouble 起点算的绝对偏移」，这是 ditto 的做法；
    // 早先按 ATTR 块相对算，macOS 能列出条目却拒绝回贴属性，别改回去。
    const HEADER_LEN: usize = 26; // magic4 + version4 + filler16 + 条目数2
    const FINDER_LEN: usize = 34; // id=9 块开头：32B FinderInfo + 2B 对齐
    const ATTR_HEADER: usize = 36; // magic4 + 6×u32 + 条数4

    let block_start = HEADER_LEN + 24;
    let attr_start = block_start + FINDER_LEN;
    let data_start_base = attr_start + ATTR_HEADER;

    // 资源叉单拎出来放 id=2：ditto 和归档实用工具都按这个约定读，混在 ATTR
    // 表里它们认不出来，解包后属性在、资源叉丢。
    let resource = attrs
        .iter()
        .find(|(name, _)| name == RESOURCE_FORK_NAME)
        .map(|(_, value)| value.clone())
        .unwrap_or_default();
    let plain: Vec<&(String, Vec<u8>)> =
        attrs.iter().filter(|(name, _)| name != RESOURCE_FORK_NAME).collect();

    // 记录表：每个名字按 4 字节对齐；值区接在后面，同样对齐
    let mut table = Vec::new();
    for (name, _) in &plain {
        table.extend_from_slice(&[0u8; 4]); // 值偏移占位
        table.extend_from_slice(&[0u8; 4]); // 值长度占位
        table.push(0); // 保留位，ditto 也写 0；名字长度从下一字节开始
        // 名字长度含结尾的 NUL，ditto / 归档实用工具都按这个口径读
        table.extend_from_slice(&((name.len() + 1) as u16).to_be_bytes());
        table.extend_from_slice(name.as_bytes());
        table.push(0);
        while table.len() % 4 != 0 {
            table.push(0);
        }
    }

    let mut data = Vec::new();
    let mut offsets = Vec::with_capacity(plain.len());
    for (_, value) in &plain {
        offsets.push((data_start_base + table.len() + data.len()) as u32);
        // 值区首尾相接，不补齐：ditto 就是这么写的，补齐会让长度对不上
        data.extend_from_slice(value);
    }

    // 回填记录表
    let mut cursor = 0usize;
    for (index, (name, value)) in plain.iter().enumerate() {
        table[cursor..cursor + 4].copy_from_slice(&offsets[index].to_be_bytes());
        table[cursor + 4..cursor + 8].copy_from_slice(&(value.len() as u32).to_be_bytes());
        cursor += 11 + name.len() + 1;
        while cursor % 4 != 0 {
            cursor += 1;
        }
    }

    let attr_len = ATTR_HEADER + table.len() + data.len();
    let finder_len = FINDER_LEN + attr_len;
    let total_len = block_start + finder_len + resource.len();
    let mut attr = Vec::with_capacity(attr_len);
    attr.extend_from_slice(ATTR_MAGIC);
    attr.extend_from_slice(&0u32.to_be_bytes()); // 调试标记
    attr.extend_from_slice(&(total_len as u32).to_be_bytes()); // 整份记录长度
    attr.extend_from_slice(&((data_start_base + table.len()) as u32).to_be_bytes()); // 值区起点（绝对）
    attr.extend_from_slice(&(data.len() as u32).to_be_bytes());
    attr.extend_from_slice(&[0u8; 12]); // 保留
    attr.extend_from_slice(&(plain.len() as u32).to_be_bytes());
    attr.extend_from_slice(&table);
    attr.extend_from_slice(&data);

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&MAGIC.to_be_bytes());
    out.extend_from_slice(&VERSION.to_be_bytes());
    out.extend_from_slice(b"Mac OS X        ");
    out.extend_from_slice(&2u16.to_be_bytes());
    out.extend_from_slice(&ENTRY_FINDER_INFO.to_be_bytes());
    out.extend_from_slice(&(block_start as u32).to_be_bytes());
    out.extend_from_slice(&(finder_len as u32).to_be_bytes());
    // 资源叉条目：没有资源叉时退化成「偏移指到文件末尾、长度 0」，与 ditto 一致
    out.extend_from_slice(&ENTRY_RESOURCE_FORK.to_be_bytes());
    out.extend_from_slice(&((block_start + finder_len) as u32).to_be_bytes());
    out.extend_from_slice(&(resource.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0u8; FINDER_LEN]);
    out.extend_from_slice(&attr);
    out.extend_from_slice(&resource);
    out
}

/// 从 AppleDouble 内容里取回属性列表；不是 AppleDouble 就返回空。
pub fn parse_apple_double(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    if bytes.len() < 26 {
        return out;
    }
    let be32 = |at: usize| -> Option<u32> {
        bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    if be32(0) != Some(MAGIC) {
        return out;
    }
    let count = u16::from_be_bytes([bytes[24], bytes[25]]) as usize;
    for index in 0..count {
        let at = 26 + index * 12;
        let Some(id) = be32(at) else { break };
        let Some(offset) = be32(at + 4) else { break };
        let Some(len) = be32(at + 8) else { break };
        if id == ENTRY_RESOURCE_FORK {
            // 有内容的资源叉还原成同名 xattr；长度 0 的是占位，跳过
            if let Some(chunk) = bytes.get(offset as usize..offset as usize + len as usize) {
                if !chunk.is_empty() {
                    out.push((RESOURCE_FORK_NAME.to_string(), chunk.to_vec()));
                }
            }
            continue;
        }
        if id != ENTRY_FINDER_INFO {
            continue;
        }
        let start = offset as usize;
        let end = start.saturating_add(len as usize).min(bytes.len());
        let Some(block) = bytes.get(start..end) else { continue };
        out = parse_attr_block(block, start);
    }
    out
}

fn parse_attr_block(raw: &[u8], raw_start: usize) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    // ATTR 跟在 FinderInfo 之后，位置不一定刚好 32：直接找魔数
    let Some(pos) = raw.windows(4).position(|w| w == ATTR_MAGIC) else {
        return out;
    };
    let block = &raw[pos..];
    // 值偏移是「整份 AppleDouble 的绝对偏移」，换算出相对 ATTR 的起点
    let attr_at = raw_start + pos;
    let be32 = |at: usize| -> Option<u32> {
        block.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    };
    let Some(count) = be32(32) else { return out };
    let mut at = 36usize;
    for _ in 0..count {
        let Some(offset) = be32(at) else { break };
        let Some(len) = be32(at + 4) else { break };
        // 名字长度在条目 +9（前面 4+4 偏移长度，再 1 字节保留）
        let name_len = match block.get(at + 9..at + 11) {
            Some(b) => u16::from_be_bytes([b[0], b[1]]) as usize,
            None => break,
        };
        let Some(raw_name) = block.get(at + 11..at + 11 + name_len) else {
            break;
        };
        // 长度含结尾 NUL，切掉再用
        let name = String::from_utf8_lossy(raw_name)
            .trim_end_matches('\0')
            .to_string();
        let absolute = offset as usize;
        let relative = absolute.checked_sub(attr_at).unwrap_or(absolute);
        let end = relative.saturating_add(len as usize);
        if let Some(value) = block.get(relative..end) {
            out.push((name, value.to_vec()));
        }
        at += 11 + name_len;
        while at % 4 != 0 {
            at += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_double_round_trip() {
        let attrs = vec![
            (
                "com.apple.metadata:_kMDItemUserTags".to_string(),
                b"<plist><array><string>Red\n6</string></array></plist>".to_vec(),
            ),
            ("user.demo".to_string(), b"hi".to_vec()),
        ];
        let bytes = build_apple_double(&attrs);
        assert_eq!(&bytes[0..4], &[0x00, 0x05, 0x16, 0x07]);
        let back = parse_apple_double(&bytes);
        assert_eq!(back, attrs);
    }

}
