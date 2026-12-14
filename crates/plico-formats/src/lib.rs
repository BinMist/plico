//! 各格式的具体实现。一个格式一个文件，加新格式时按同样结构扩展。

mod cli_list;
pub mod create;
mod iso_reader;
pub mod rar_cli;
mod rar_reader;
mod sevenzip_cli;
mod sevenz_reader;
mod stage;
mod stream_reader;
pub mod technical;
mod tar_reader;
mod zip_aes;
mod zip_parallel;
mod zip_reader;
pub mod xattr;
mod zip_time;

pub use iso_reader::IsoReader;
pub use create::{create, resolve_output_path, CreateOptions, CreateReport, OutputFormat, SymlinkPolicy};

pub use rar_reader::RarReader;
pub use sevenzip_cli::find_7zz;
pub use sevenz_reader::SevenZReader;
pub use stream_reader::{Codec, StreamReader};
pub use tar_reader::{Layer, TarReader};
pub use xattr::{parse_apple_double, read as read_xattrs, write as write_xattrs};
pub use zip_reader::ZipReader;

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use plico_core::{
    ArchiveReader, ExtractOptions, ExtractReport, Format, PlicoError, Progress, Result,
};

/// 分卷归档的段列表，按「第一段 → 最后一段」排好；不是分卷就返回 `None`。
///
/// 现在认四种命名：
/// - `a.zip.001`、`a.zip.002`…（我们自己的切分，7-Zip 也这么叫）
/// - `a.part1.rar`、`a.part01.rar`（WinRAR 新式分卷）
/// - `a.z01`、`a.z02`… 加末尾的 `a.zip`（WinRAR / 老 zip 跨卷）
/// - `a.rar`、`a.r00`、`a.r01`…（老式 RAR 分卷，`.rar` 是第一段）
///
/// 打开中间某一段也能认出来：从第一段开始数，数到断档为止。
fn split_parts(path: &Path) -> Option<Vec<PathBuf>> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let parent = path.parent()?;
    let lower = name.to_ascii_lowercase();

    // 1) xxx.001 起头（打开 .002 也认，从 .001 数起）
    if lower.len() > 4
        && lower.as_bytes()[lower.len() - 4] == b'.'
        && lower[lower.len() - 3..].bytes().all(|b| b.is_ascii_digit())
    {
        let base = &name[..name.len() - 4];
        let mut parts = Vec::new();
        for index in 1..10_000 {
            let candidate = parent.join(format!("{base}.{index:03}"));
            if !candidate.exists() {
                break;
            }
            parts.push(candidate);
        }
        return (parts.len() > 1).then_some(parts);
    }

    // 2) xxx.partN.rar
    if lower.ends_with(".rar") {
        let body = &name[..name.len() - 4];
        let body_lower = body.to_ascii_lowercase();
        if let Some(at) = body_lower.rfind(".part") {
            let digits = &body[at + 5..];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let stem = &body[..at];
                let width = digits.len();
                let mut parts = Vec::new();
                for index in 1..10_000 {
                    let padded = parent.join(format!("{stem}.part{index:0width$}.rar"));
                    let plain = parent.join(format!("{stem}.part{index}.rar"));
                    let candidate = if padded.exists() { padded } else { plain };
                    if !candidate.exists() {
                        break;
                    }
                    parts.push(candidate);
                }
                return (parts.len() > 1).then_some(parts);
            }
        }

        // 4a) 老式 RAR：a.rar + a.r00 + a.r01…
        let stem = &name[..name.len() - 4];
        let first = parent.join(format!("{stem}.r00"));
        if first.exists() {
            let mut parts = vec![path.to_path_buf()];
            for index in 0..10_000 {
                let candidate = parent.join(format!("{stem}.r{index:02}"));
                if !candidate.exists() {
                    break;
                }
                parts.push(candidate);
            }
            return (parts.len() > 1).then_some(parts);
        }
    }

    // 4b) 打开的是 a.r00 之类：补上最前面的 a.rar
    let bytes = lower.as_bytes();
    let old_rar_part = lower.len() >= 5
        && bytes[lower.len() - 4] == b'.'
        && bytes[lower.len() - 3] == b'r'
        && bytes[lower.len() - 2].is_ascii_digit()
        && bytes[lower.len() - 1].is_ascii_digit();
    if old_rar_part {
        let stem = &name[..name.len() - 4];
        let mut parts = Vec::new();
        let head = parent.join(format!("{stem}.rar"));
        if head.exists() {
            parts.push(head);
        }
        for index in 0..10_000 {
            let candidate = parent.join(format!("{stem}.r{index:02}"));
            if !candidate.exists() {
                break;
            }
            parts.push(candidate);
        }
        return (parts.len() > 1).then_some(parts);
    }

    // 3) 老式跨卷 zip：a.z01 + a.z02 … 最后一段是 a.zip
    if lower.ends_with(".zip") {
        let stem = &name[..name.len() - 4];
        if parent.join(format!("{stem}.z01")).exists() {
            let mut parts = Vec::new();
            for index in 1..100 {
                let candidate = parent.join(format!("{stem}.z{index:02}"));
                if !candidate.exists() {
                    break;
                }
                parts.push(candidate);
            }
            parts.push(path.to_path_buf());
            return Some(parts);
        }
    } else if let Some(stem) = zip_volume_stem(&name) {
        let mut parts = Vec::new();
        for index in 1..100 {
            let candidate = parent.join(format!("{stem}.z{index:02}"));
            if !candidate.exists() {
                break;
            }
            parts.push(candidate);
        }
        let tail = parent.join(format!("{stem}.zip"));
        if tail.exists() {
            parts.push(tail);
        }
        return (parts.len() > 1).then_some(parts);
    }

    None
}

/// 分卷 RAR 的首卷：`a.part1.rar` 就是首卷，`a.r00` 则要找同目录的 `a.rar`。
/// 不是分卷 RAR 就返回 None。
fn rar_volume_head(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_string_lossy().to_string();
    let lower = name.to_ascii_lowercase();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));

    // a.part1.rar / a.part001.rar（含打开的是第 N 卷的情况）
    if lower.ends_with(".rar") {
        if let Some(at) = lower.rfind(".part") {
            let digits = &lower[at + 5..lower.len() - 4];
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                let stem = &name[..at];
                let width = digits.len();
                for index in 1..10_000 {
                    let padded = parent.join(format!("{stem}.part{index:0width$}.rar"));
                    let plain = parent.join(format!("{stem}.part{index}.rar"));
                    let candidate = if padded.exists() { padded } else { plain };
                    if candidate.exists() {
                        return Some(candidate);
                    }
                }
            }
        }
        // 老式跨卷：a.rar + a.r00 + a.r01…，同样交给 7zz 自己顺着读
        let stem = &name[..name.len() - 4];
        if parent.join(format!("{stem}.r00")).exists() {
            return Some(path.to_path_buf());
        }
        return None;
    }

    // a.r00 / a.r01 …：首卷是 a.rar
    let bytes = lower.as_bytes();
    if lower.len() >= 5
        && bytes[lower.len() - 4] == b'.'
        && bytes[lower.len() - 3] == b'r'
        && bytes[lower.len() - 2].is_ascii_digit()
        && bytes[lower.len() - 1].is_ascii_digit()
    {
        let head = parent.join(format!("{}.rar", &name[..name.len() - 4]));
        if head.exists() {
            return Some(head);
        }
    }

    None
}

/// `a.zip.z01` / `a.z01` / `a.z07` 都算：返回去掉 `.zNN` 的基名（保留原始大小写）。
fn zip_volume_stem(name: &str) -> Option<&str> {
    if name.len() < 5 {
        return None;
    }
    let bytes = name.as_bytes();
    let tail = &bytes[name.len() - 4..];
    if tail[0] == b'.'
        && (tail[1] == b'z' || tail[1] == b'Z')
        && tail[2].is_ascii_digit()
        && tail[3].is_ascii_digit()
    {
        return Some(&name[..name.len() - 4]);
    }
    None
}

/// 分卷归档在读取前拼回一个连续文件。
///
/// 之所以落临时文件而不是实现一个跨段的 `Read + Seek`：三个读取器分别要
/// `File`、`BufReader` 和自己的 seek 语义，泛型化改动面比这里大一倍，
/// 而分卷本身就是为了好分发、体积不大的场景。
///
/// 结果按“段路径 + 段长度 + 修改时间”缓存，同一份分卷反复打开不会重复拼接。
pub fn materialize(path: &Path) -> Result<PathBuf> {
    // RAR 分卷不能拼接：每卷头部写着「后面还有卷」，拼成一个大文件反而读不了，
    // 而 7zz 自己就会顺着 `.part1.rar` / `.r00` 往下找，直接把首卷给它。
    if let Some(head) = rar_volume_head(path) {
        return Ok(head);
    }
    let Some(parts) = split_parts(path) else {
        return Ok(path.to_path_buf());
    };

    let mut key: u64 = 0xcbf2_9ce4_8422_2325;
    let mut total = 0u64;
    for part in &parts {
        let meta = fs::metadata(part)?;
        total += meta.len();
        let stamp = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        for byte in part.display().to_string().bytes().chain(meta.len().to_le_bytes()).chain(stamp.to_le_bytes()) {
            key ^= byte as u64;
            key = key.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    let cache = std::env::temp_dir().join(format!("plico-split-{key:016x}.bin"));
    if fs::metadata(&cache).map(|m| m.len() == total).unwrap_or(false) {
        return Ok(cache);
    }

    let staging = cache.with_extension("joining");
    {
        let mut out = File::create(&staging)?;
        for part in &parts {
            let mut input = File::open(part)?;
            std::io::copy(&mut input, &mut out)?;
        }
        out.sync_all()?;
    }
    fs::rename(&staging, &cache)?;
    Ok(cache)
}

/// 探测格式，并把 `.tar.bz2` 这类复合格式从单文件流里区分出来。
///
/// 复合判定要解 512 字节看看是不是 tar，比纯魔数贵一点，但只在打开归档时做一次。
pub fn detect_format(path: &Path) -> Format {
    let base = plico_core::detect(path);
    let codec = match base {
        Format::Gzip | Format::TarGz => Codec::Gzip,
        Format::Bzip2 => Codec::Bzip2,
        Format::Xz => Codec::Xz,
        Format::Zstd => Codec::Zstd,
        Format::Lzma => Codec::Lzma,
        Format::Lzip => Codec::Lzip,
        Format::Brotli => Codec::Brotli,
        Format::Lz4 => Codec::Lz4,
        other => return other,
    };
    if stream_reader::inner_is_tar(path, codec) {
        match codec {
            Codec::Gzip => Format::TarGz,
            Codec::Bzip2 => Format::TarBz2,
            Codec::Xz => Format::TarXz,
            Codec::Zstd => Format::TarZstd,
            // tar.lz / tar.lz4 / tar.br / tar.lzma 极罕见，不做复合识别：
            // 先当单流解（结果是 .tar），用户再解一层就行
            Codec::Lzma | Codec::Lzip | Codec::Brotli | Codec::Lz4 => codec.format(),
        }
    } else {
        codec.format()
    }
}

/// 按魔数探测结果选择实现。
///
/// 未实现的格式返回 `Unsupported` 而不是假装成功——GUI 依赖这个区分
/// 来显示“能预览但暂时不能解压”，而不是笼统的打开失败。
pub fn open(path: &Path) -> Result<Box<dyn ArchiveReader>> {
    open_with_password(path, None)
}

/// 带密码打开。只有 7z 的加密头需要它：不给密码时 `open` 拿到的是
/// 一个条目为空的锁定读取器，界面据此去问密码，再带密码重开一次。
pub fn open_with_password(path: &Path, password: Option<&str>) -> Result<Box<dyn ArchiveReader>> {
    let joined = materialize(path)?;
    let path = joined.as_path();
    match detect_format(path) {
        Format::Zip => Ok(Box::new(ZipReader::open(path)?)),
        Format::SevenZip => Ok(Box::new(SevenZReader::open_with_password(path, password)?)),
        Format::Rar => Ok(Box::new(RarReader::open_with_password(path, password)?)),
        Format::Tar => Ok(Box::new(TarReader::open(path, Layer::None)?)),
        Format::TarGz => Ok(Box::new(TarReader::open(path, Layer::Gzip)?)),
        Format::TarBz2 => Ok(Box::new(TarReader::open(path, Layer::Bzip2)?)),
        Format::TarXz => Ok(Box::new(TarReader::open(path, Layer::Xz)?)),
        Format::TarZstd => Ok(Box::new(TarReader::open(path, Layer::Zstd)?)),
        Format::Gzip => Ok(Box::new(StreamReader::open(path, Codec::Gzip)?)),
        Format::Bzip2 => Ok(Box::new(StreamReader::open(path, Codec::Bzip2)?)),
        Format::Xz => Ok(Box::new(StreamReader::open(path, Codec::Xz)?)),
        Format::Zstd => Ok(Box::new(StreamReader::open(path, Codec::Zstd)?)),
        Format::Lzma => Ok(Box::new(StreamReader::open(path, Codec::Lzma)?)),
        Format::Lzip => Ok(Box::new(StreamReader::open(path, Codec::Lzip)?)),
        Format::Brotli => Ok(Box::new(StreamReader::open(path, Codec::Brotli)?)),
        Format::Lz4 => Ok(Box::new(StreamReader::open(path, Codec::Lz4)?)),
        Format::Iso => Ok(Box::new(IsoReader::open(path)?)),
        other => Err(PlicoError::Unsupported(other.to_string())),
    }
}

/// 整包只有一个顶层目录、这个目录又和目标里已有的同名目录冲突时，
/// 把根目录整体换成一个不冲突的名字，子条目跟着走。
///
/// 不这么做的话，目录条目会被改成 `x (1)`，而子文件仍按 `x/...` 落盘，
/// 结果是空目录加一堆散落在原处的文件——比直接覆盖还糟。
/// 解压前的空间预检。
///
/// 按条目表算「要写出多少字节」——这是保守估计：个别格式的大小字段可能偏小，
/// 所以再留 16MB 余量。估不准最多是提前提示一次，不会误伤正常解压。
fn precheck_space(entries: &[plico_core::Entry], options: &ExtractOptions) -> Result<()> {
    let needed: u64 = entries
        .iter()
        .filter(|e| !e.is_dir && options.accepts(&e.path))
        .map(|e| e.size)
        .sum();
    plico_core::space::ensure_space(
        &options.dest,
        needed.saturating_add(plico_core::space::SLACK / 4),
    )
}

fn plan_root(entries: &[plico_core::Entry], options: &ExtractOptions) -> ExtractOptions {
    let mut planned = options.clone();
    planned.root_remap = None;
    if options.conflict != plico_core::ConflictPolicy::Rename {
        return planned;
    }

    let mut root: Option<&str> = None;
    let mut has_child = false;
    for entry in entries {
        if entry.path.is_empty() {
            continue;
        }
        // `__MACOSX` 是元数据树，不算内容的一部分；放进来会让「只有一个顶层目录」
        // 的判断失效，撞名时就不整体改名了
        if entry.path == "__MACOSX" || entry.path.starts_with("__MACOSX/") {
            continue;
        }
        let mut parts = entry.path.splitn(2, '/');
        let head = parts.next().unwrap_or("");
        // 顶层直接放文件的包没有「根目录」可言，不参与改名
        if parts.next().is_some() {
            has_child = true;
        }
        match root {
            None => root = Some(head),
            Some(current) if current == head => {}
            Some(_) => return planned,
        }
    }
    let Some(root) = root else {
        return planned;
    };
    if !has_child {
        return planned;
    }
    let target = options.dest.join(root);
    if !target.exists() {
        return planned;
    }
    // 空壳直接复用：上一次失败（密码打错、包损坏）会留下一串空目录，没有内容可撞
    if target.is_dir() && is_empty_tree(&target, 0) {
        return planned;
    }

    let renamed = plico_core::unique_path(&target);
    if let Some(name) = renamed.file_name() {
        planned.root_remap = Some((root.to_string(), name.to_string_lossy().to_string()));
    }
    planned
}

/// 流式解压入口。三种回调让调用方（CLI / GUI）各自决定进度怎么显示、
/// 取消怎么触发，格式实现本身不关心。
pub fn extract(
    path: &Path,
    options: &ExtractOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<ExtractReport> {
    let joined = materialize(path)?;
    let path = joined.as_path();
    match detect_format(path) {
        Format::Zip => {
            let r = ZipReader::open(path)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::SevenZip => {
            let r = SevenZReader::open_with_password(path, options.password.as_deref())?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Rar => {
            let r = RarReader::open_with_password(path, options.password.as_deref())?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Tar => {
            let r = TarReader::open(path, Layer::None)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::TarGz => {
            let r = TarReader::open(path, Layer::Gzip)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::TarBz2 => {
            let r = TarReader::open(path, Layer::Bzip2)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::TarXz => {
            let r = TarReader::open(path, Layer::Xz)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::TarZstd => {
            let r = TarReader::open(path, Layer::Zstd)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Gzip => {
            let r = StreamReader::open(path, Codec::Gzip)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Bzip2 => {
            let r = StreamReader::open(path, Codec::Bzip2)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Xz => {
            let r = StreamReader::open(path, Codec::Xz)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Zstd => {
            let r = StreamReader::open(path, Codec::Zstd)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Lzma => {
            let r = StreamReader::open(path, Codec::Lzma)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Lzip => {
            let r = StreamReader::open(path, Codec::Lzip)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Brotli => {
            let r = StreamReader::open(path, Codec::Brotli)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Lz4 => {
            let r = StreamReader::open(path, Codec::Lz4)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        Format::Iso => {
            let r = IsoReader::open(path)?;
            precheck_space(r.entries(), options)?;
            let o = plan_root(r.entries(), options);
            r.extract(&o, on_progress, should_cancel)
        }
        other => Err(PlicoError::Unsupported(other.to_string())),
    }
}

/// 校验归档：把内容整体读一遍，顺带验证 CRC / 校验和。
///
/// 返回解出的总字节数；失败即视为归档损坏（或密码不对）。
pub fn verify(
    path: &Path,
    password: Option<&str>,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<u64> {
    let joined = materialize(path)?;
    let path = joined.as_path();
    match detect_format(path) {
        Format::Zip => ZipReader::open(path)?.verify(password, on_progress, should_cancel),
        Format::SevenZip => {
            SevenZReader::open_with_password(path, password)?.verify(password, should_cancel)
        }
        Format::Rar => RarReader::open_with_password(path, password)?.verify(password, should_cancel),
        Format::Tar => TarReader::open(path, Layer::None)?.verify(on_progress, should_cancel),
        Format::TarGz => TarReader::open(path, Layer::Gzip)?.verify(on_progress, should_cancel),
        Format::TarBz2 => TarReader::open(path, Layer::Bzip2)?.verify(on_progress, should_cancel),
        Format::TarXz => TarReader::open(path, Layer::Xz)?.verify(on_progress, should_cancel),
        Format::TarZstd => TarReader::open(path, Layer::Zstd)?.verify(on_progress, should_cancel),
        Format::Gzip => StreamReader::open(path, Codec::Gzip)?.verify(should_cancel),
        Format::Bzip2 => StreamReader::open(path, Codec::Bzip2)?.verify(should_cancel),
        Format::Xz => StreamReader::open(path, Codec::Xz)?.verify(should_cancel),
        Format::Zstd => StreamReader::open(path, Codec::Zstd)?.verify(should_cancel),
        Format::Lzma => StreamReader::open(path, Codec::Lzma)?.verify(should_cancel),
        Format::Lzip => StreamReader::open(path, Codec::Lzip)?.verify(should_cancel),
        Format::Brotli => StreamReader::open(path, Codec::Brotli)?.verify(should_cancel),
        Format::Lz4 => StreamReader::open(path, Codec::Lz4)?.verify(should_cancel),
        Format::Iso => IsoReader::open(path)?.verify(password, should_cancel),
        other => Err(PlicoError::Unsupported(other.to_string())),
    }
}

/// 整棵子树里一个文件都没有。只看到目录就继续往下，最多看 32 层防环。
fn is_empty_tree(dir: &Path, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !is_empty_tree(&path, depth + 1) {
                return false;
            }
        } else {
            return false;
        }
    }
    true
}
