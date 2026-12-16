use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use bzip2::write::BzEncoder as Bz2Encoder;
use bzip2::Compression as Bz2Compression;
use flate2::write::GzEncoder;
use flate2::Compression;
use xz2::write::XzEncoder;
use plico_core::{PlicoError, Progress, Result};

/// 创建的归档格式。rar / 7z 的写入放到下一阶段，先保证 zip 与 tar 家族可用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputFormat {
    Zip,
    SevenZ,
    /// RAR5。只能靠 RARLAB 的 `rar` 命令行写，7-Zip 写不了。
    Rar,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    /// 以下是单文件流：没有包结构，只压一个文件（`.tar.gz` 才装得下目录）
    Gz,
    Bz2,
    Xz,
    Zstd,
    /// 以下四个同样是单文件流，P19 补齐
    Lzma,
    Lzip,
    Brotli,
    Lz4,
}

impl OutputFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            OutputFormat::Zip => "zip",
            OutputFormat::SevenZ => "7z",
            OutputFormat::Rar => "rar",
            OutputFormat::Tar => "tar",
            OutputFormat::TarGz => "tar.gz",
            OutputFormat::TarBz2 => "tar.bz2",
            OutputFormat::TarXz => "tar.xz",
            OutputFormat::TarZst => "tar.zst",
            OutputFormat::Gz => "gz",
            OutputFormat::Bz2 => "bz2",
            OutputFormat::Xz => "xz",
            OutputFormat::Zstd => "zst",
            OutputFormat::Lzma => "lzma",
            OutputFormat::Lzip => "lz",
            OutputFormat::Brotli => "br",
            OutputFormat::Lz4 => "lz4",
        }
    }

    /// 从偏好设置里的字符串还原格式。GUI、Finder 服务、CLI 都走这一张表。
    pub fn parse(name: &str) -> Option<OutputFormat> {
        Some(match name {
            "zip" => OutputFormat::Zip,
            "7z" => OutputFormat::SevenZ,
            "rar" => OutputFormat::Rar,
            "tar" => OutputFormat::Tar,
            "tar.gz" => OutputFormat::TarGz,
            "tar.bz2" => OutputFormat::TarBz2,
            "tar.xz" => OutputFormat::TarXz,
            "tar.zst" => OutputFormat::TarZst,
            "gz" => OutputFormat::Gz,
            "bz2" => OutputFormat::Bz2,
            "xz" => OutputFormat::Xz,
            "zst" => OutputFormat::Zstd,
            "lzma" => OutputFormat::Lzma,
            "lz" | "lzip" => OutputFormat::Lzip,
            "br" | "brotli" => OutputFormat::Brotli,
            "lz4" => OutputFormat::Lz4,
            _ => return None,
        })
    }

    /// 单文件流：产物里没有条目表，只容得下一个文件，也不支持分卷。
    pub fn is_single_stream(self) -> bool {
        matches!(
            self,
            OutputFormat::Gz
                | OutputFormat::Bz2
                | OutputFormat::Xz
                | OutputFormat::Zstd
                | OutputFormat::Lzma
                | OutputFormat::Lzip
                | OutputFormat::Brotli
                | OutputFormat::Lz4
        )
    }

    /// 能不能加密写入。
    ///
    /// 7z 的 AES 写入 sevenz-rust 0.6 不提供，但内置 7zz 能写，所以 7z 也算支持——
    /// 实际走 `write_with_7zz`，没装 7-Zip 会在那一步报错。tar 家族本身没有加密概念。
    pub fn supports_password(self) -> bool {
        matches!(
            self,
            OutputFormat::Zip | OutputFormat::SevenZ | OutputFormat::Rar
        )
    }

    /// 文件选择器里的扩展名列表。
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            OutputFormat::Zip => &["zip"],
            OutputFormat::SevenZ => &["7z"],
            OutputFormat::Rar => &["rar"],
            OutputFormat::Tar => &["tar"],
            OutputFormat::TarGz => &["tar.gz", "tgz"],
            OutputFormat::TarBz2 => &["tar.bz2", "tbz2"],
            OutputFormat::TarXz => &["tar.xz", "txz"],
            OutputFormat::TarZst => &["tar.zst", "tzst"],
            OutputFormat::Gz => &["gz"],
            OutputFormat::Bz2 => &["bz2"],
            OutputFormat::Xz => &["xz"],
            OutputFormat::Zstd => &["zst"],
            OutputFormat::Lzma => &["lzma"],
            OutputFormat::Lzip => &["lz"],
            OutputFormat::Brotli => &["br"],
            OutputFormat::Lz4 => &["lz4"],
        }
    }

    /// 按扩展名猜格式，猜不出按 zip——用户输入 `foo.zip` 是最常见路径。
    pub fn from_path(path: &Path) -> Self {
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            OutputFormat::TarGz
        } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
            OutputFormat::TarBz2
        } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
            OutputFormat::TarXz
        } else if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
            OutputFormat::TarZst
        } else if name.ends_with(".7z") {
            OutputFormat::SevenZ
        } else if name.ends_with(".rar") {
            OutputFormat::Rar
        } else if name.ends_with(".tar") {
            OutputFormat::Tar
        } else if name.ends_with(".gz") || name.ends_with(".tgz") {
            OutputFormat::Gz
        } else if name.ends_with(".bz2") || name.ends_with(".tbz2") {
            OutputFormat::Bz2
        } else if name.ends_with(".xz") || name.ends_with(".txz") {
            OutputFormat::Xz
        } else if name.ends_with(".zst") || name.ends_with(".tzst") {
            OutputFormat::Zstd
        } else if name.ends_with(".lzma") {
            OutputFormat::Lzma
        } else if name.ends_with(".lz") {
            OutputFormat::Lzip
        } else if name.ends_with(".br") {
            OutputFormat::Brotli
        } else if name.ends_with(".lz4") {
            OutputFormat::Lz4
        } else {
            OutputFormat::Zip
        }
    }
}

/// 符号链接怎么处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SymlinkPolicy {
    /// 不写入（默认）：链接可能成环，也可能把归档外的文件带进来
    Skip,
    /// 原样保留成链接（只有 7z 支持，走 7zz 的 `-snl`）
    Store,
    /// 跟随到目标，按普通文件/目录收（7zz 的默认行为也是这个）
    Follow,
}

#[derive(Debug, Clone)]
pub struct CreateOptions {
    pub format: OutputFormat,
    /// 压缩等级 0–9，zip 的 deflate 与各 tar 层共用；tar / 7z 尽力而为。
    pub level: u32,
    /// 7z 固实压缩：开着走 7zz 的 `-ms=on`，关着用内置 writer（非固实）
    pub solid: bool,
    /// 符号链接策略，见 [`SymlinkPolicy`]
    pub symlinks: SymlinkPolicy,
    pub preserve_mode: bool,
    /// zip 走 AES-256 条目加密，7z 走 AES-256 内容加密。
    pub password: Option<String>,
    /// 只对 7z 生效：连文件名一起加密（`-mhe=on`）。没有密码时无意义，会被忽略。
    pub header_encryption: bool,
    /// 分卷大小（字节）。`None` 或 0 表示不分割。
    ///
    /// 写完再切：产物是 `a.zip.001`、`a.zip.002`…，原归档不保留。
    pub split: Option<u64>,
    /// 把扩展属性（Finder 彩色标签、下载来源、资源叉）一起写进包。
    ///
    /// zip 走 `__MACOSX/._name` 的 AppleDouble 记录，tar 走 pax 的
    /// `SCHILY.xattr.*`；7z / RAR 没有放这些数据的地方，开着也不生效。
    pub keep_xattrs: bool,
    /// 跳过 `.DS_Store`、`._*`、`__MACOSX` 这类 Mac 元数据，默认开——它们
    /// 在别的系统上是垃圾，进包里只会让人莫名多看到一堆点文件。
    pub exclude_mac: bool,
    /// 归档写成功后删除源。不可恢复，由调用方负责二次确认。
    pub delete_source: bool,
    /// 线程数上限。`None` 或 0 交给引擎自己决定（7z 默认吃满核数）
    pub threads: Option<u32>,
    /// 排除规则：`*` 任意多字符、`?` 单字符，按归档内相对路径与文件名两套口径匹配。
    /// 7z 分支转成 `-xr!`，zip/tar 分支在收集阶段就跳过
    pub exclude: Vec<String>,
    /// 每个源单独打一个包（`a.zip`、`b.zip`），而不是合成一个。
    pub each: bool,
    /// 写完后把产物本身解一遍做校验，不通过就报错并删掉产物。
    pub verify: bool,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::Zip,
            level: 6,
            solid: false,
            symlinks: SymlinkPolicy::Skip,
            preserve_mode: true,
            password: None,
            header_encryption: false,
            split: None,
            exclude_mac: true,
            keep_xattrs: true,
            delete_source: false,
            threads: None,
            exclude: Vec::new(),
            each: false,
            verify: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct CreateReport {
    pub files: usize,
    pub bytes: u64,
    /// 符号链接、设备文件等未写入的条目
    pub skipped: usize,
    /// 最终落盘路径。同名已存在时会改成 `xxx (1).zip`，所以可能不等于入参。
    /// 分卷时是第一段（`xxx.zip.001`）。
    pub dest: PathBuf,
    /// 分卷段数，0 表示没分割
    pub parts: usize,
    /// 实际产物。正常是一个，`each` 时每个源一个。
    pub outputs: Vec<PathBuf>,
    /// 已删除的源个数（`delete_source`）
    pub deleted: usize,
    /// `each` 模式下建失败的源个数（其余源照常成包）
    pub failed: usize,
}

/// 目标已存在就退成 `a (1).zip`，和 Finder / 系统解压的行为一致。
pub fn resolve_output_path(target: &Path) -> PathBuf {
    if target.exists() {
        plico_core::unique_path(target)
    } else {
        target.to_path_buf()
    }
}

pub(crate) struct Candidate {
    /// 归档内路径，`/` 分隔
    pub(crate) name: String,
    pub(crate) source: PathBuf,
    pub(crate) mode: u32,
    pub(crate) mtime: Option<u64>,
    /// 目录条目：只占位不读内容，但空目录全靠它才留得下来
    pub(crate) is_dir: bool,
}

/// 创建归档。
///
/// 目录递归收进去，归档内路径以被拖入的目录名为根——和 Finder 里
/// “压缩”一个文件夹一致，解压时不会散落一地。
pub fn create(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    if options.each && sources.len() > 1 {
        return create_each(archive, sources, options, on_progress, should_cancel);
    }
    create_one(archive, sources, options, on_progress, should_cancel)
}

/// 每个源单独一个归档，落在 `archive` 同一目录、以源名命名。
fn create_each(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    let dir = archive.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
    let ext = options.format.extensions()[0];
    let opts = CreateOptions {
        each: false,
        ..options.clone()
    };
    let total = sources.len();
    let mut merged = CreateReport::default();

    for (index, source) in sources.iter().enumerate() {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        let stem = source
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .ok_or_else(|| PlicoError::Other(format!("路径没有文件名：{}", source.display())))?;
        let target = dir.join(format!("{stem}.{ext}"));

        // 总进度按「第几个源」摊平，单个包内部再按字节细分
        let mut cb = |p: Progress| {
            let span = 1_000_000u64;
            let part = if p.bytes_total > 0 {
                span * p.bytes_done / p.bytes_total
            } else {
                span
            };
            on_progress(Progress {
                files_done: index,
                files_total: total,
                bytes_done: index as u64 * span + part,
                bytes_total: total as u64 * span,
                current: p.current,
            });
        };

        // 单个源失败不拖垮整批：这一批是多选拖进来的，一个坏路径不该让
        // 另外九个包跟着不建。失败计数最后随通知报给用户。
        match create_one(
            &target,
            std::slice::from_ref(source),
            &opts,
            &mut cb,
            should_cancel,
        ) {
            Ok(one) => {
                merged.files += one.files;
                merged.bytes += one.bytes;
                merged.skipped += one.skipped;
                merged.parts += one.parts;
                merged.deleted += one.deleted;
                merged.outputs.extend(one.outputs);
            }
            // 取消是用户的意图，整批停在这里
            Err(PlicoError::Cancelled) => return Err(PlicoError::Cancelled),
            Err(err) => {
                // 单个源的失败原因别吞掉：批量建包最难查的就是「少了一个包」
                eprintln!("plico: 建包失败 {}：{err}", source.display());
                merged.failed += 1;
            }
        }
    }

    merged.dest = merged
        .outputs
        .first()
        .cloned()
        .unwrap_or_else(|| archive.to_path_buf());
    // 一个包都没建出来就不算成功，免得界面报「已创建 0 个包」还打勾
    if merged.outputs.is_empty() && merged.failed > 0 {
        return Err(PlicoError::Other(format!("{} 个源都没建成包", merged.failed)));
    }
    Ok(merged)
}

/// 单文件流的搬运循环：64KB 一块，回进度、看取消标记。
#[allow(clippy::too_many_arguments)]
fn copy_into(
    reader: &mut dyn Read,
    sink: &mut dyn Write,
    archive: &Path,
    total: u64,
    name: &str,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        if should_cancel() {
            let _ = fs::remove_file(archive);
            return Err(PlicoError::Cancelled);
        }
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        sink.write_all(&buffer[..read])?;
        done += read as u64;
        on_progress(Progress {
            files_done: 1,
            files_total: 1,
            bytes_done: done,
            bytes_total: total,
            current: name.to_string(),
        });
    }
    Ok(())
}

/// `.gz` / `.bz2` / `.xz` / `.zst`：把单个文件原样压成流，产物里没有包结构。
///
/// 与 tar 家族的区别只在「要不要先打 tar」——编码器和进度都复用同一套。
fn write_stream(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    if sources.len() != 1 {
        return Err(PlicoError::Other(format!(
            "{} 只能压单个文件，要压文件夹或多个文件请用 .tar.gz",
            options.format.as_str()
        )));
    }
    let source = &sources[0];
    let meta = fs::metadata(source)?;
    if meta.is_dir() {
        return Err(PlicoError::Other(format!(
            "{} 是文件夹，单文件流装不下，请用 .tar.gz",
            source.display()
        )));
    }
    if options.split.filter(|size| *size > 0).is_some() {
        return Err(PlicoError::Other(
            "单文件流不支持分卷，请改选 zip / 7z / tar".to_string(),
        ));
    }

    let archive = resolve_output_path(archive);
    let total = meta.len();
    // 先问一句装不装得下，别写到一半才 ENOSPC
    plico_core::space::ensure_space(
        archive.parent().unwrap_or_else(|| Path::new(".")),
        plico_core::space::create_estimate(total),
    )?;
    let name = source
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();

    let mut reader = BufReader::new(File::open(source)?);
    let level = options.level.min(9);
    // 不能塞进 tar_sink 的 Box<dyn Write>：zstd 的帧尾要靠 finish() 写，
    // 只靠 drop 会留下「incomplete frame」，解压时直接报错。
    match options.format {
        OutputFormat::Gz => {
            // 头里的 MTIME 写源文件的时间，解压时能原样还原；不写就是 0，等于丢掉
            let stamp = fs::metadata(source)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as u32)
                .unwrap_or(0);
            let mut sink = flate2::GzBuilder::new()
                .mtime(stamp)
                .write(File::create(&archive)?, Compression::new(level));
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            let _ = sink.finish()?;
        }
        OutputFormat::Bz2 => {
            let mut sink = Bz2Encoder::new(File::create(&archive)?, Bz2Compression::new(level));
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            let _ = sink.finish()?;
        }
        OutputFormat::Xz => {
            let mut sink = XzEncoder::new(File::create(&archive)?, level);
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            let _ = sink.finish()?;
        }
        OutputFormat::Zstd => {
            let mut sink = zstd::stream::write::Encoder::new(File::create(&archive)?, level as i32)
                .map_err(PlicoError::Io)?;
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            let _ = sink.finish()?;
        }
        OutputFormat::Lzma => {
            // .lzma（alone）自带 13 字节头与结束标记，liblzma 的 alone 编码器全包了；
            // 字典按等级给一个够用的档位，别让 9 级吃 64MB 内存
            let dict = match level {
                0..=3 => 1 << 20,
                4..=6 => 1 << 23,
                _ => 1 << 25,
            };
            let mut opts = xz2::stream::LzmaOptions::new_preset(level)
                .map_err(|e| PlicoError::Other(e.to_string()))?;
            opts.dict_size(dict);
            let stream = xz2::stream::Stream::new_lzma_encoder(&opts)
                .map_err(|e| PlicoError::Other(e.to_string()))?;
            let mut sink = xz2::write::XzEncoder::new_stream(File::create(&archive)?, stream);
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            let _ = sink.finish()?;
        }
        OutputFormat::Lzip => {
            let options = lzma_rust2::LzipOptions::default();
            let mut sink = lzma_rust2::LzipWriter::new(File::create(&archive)?, options);
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            sink.finish()?;
        }
        OutputFormat::Brotli => {
            // brotli 的等级是 0–11，不是 0–9；窗口 22 位（4MB）兼顾比例与内存
            let quality = (level as u32 * 11 / 9).min(11);
            let mut sink = brotli::CompressorWriter::new(File::create(&archive)?, 64 * 1024, quality, 22);
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            // flush() 会发 Finish 操作；不调也能靠 Drop 收尾，但错误就吞掉了
            sink.flush().map_err(PlicoError::Io)?;
        }
        OutputFormat::Lz4 => {
            let mut sink = lz4_flex::frame::FrameEncoder::new(File::create(&archive)?);
            copy_into(&mut reader, &mut sink, &archive, total, &name, on_progress, should_cancel)?;
            sink.finish().map_err(|e| PlicoError::Other(e.to_string()))?;
        }
        other => {
            return Err(PlicoError::Other(format!(
                "{} 不是单文件流",
                other.as_str()
            )))
        }
    }

    let mut report = CreateReport {
        files: 1,
        bytes: total,
        dest: archive.clone(),
        outputs: vec![archive.clone()],
        ..CreateReport::default()
    };

    // 单文件流没有 CRC 表可比，校验就是「重新解一遍，字节数与源一致」
    if options.verify {
        let ok = match crate::verify(&archive, None, &mut |_| {}, should_cancel) {
            Ok(_) => true,
            Err(_) => false,
        };
        if !ok {
            let _ = fs::remove_file(&archive);
            return Err(PlicoError::Other("产物校验失败，已删除".to_string()));
        }
    }

    if options.delete_source && remove_source(source).is_ok() {
        report.deleted = 1;
    }
    Ok(report)
}

fn create_one(
    archive: &Path,
    sources: &[PathBuf],
    options: &CreateOptions,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    if sources.is_empty() {
        return Err(PlicoError::Other("没有要归档的文件".to_string()));
    }

    // 单文件流没有条目表，走另一条更短的路径
    if options.format.is_single_stream() {
        return write_stream(archive, sources, options, on_progress, should_cancel);
    }

    // RAR 只能交给 rar 命令行：分卷、固实、加密头它一次做完，
    // 不再走 create_one 后面那套「写完再切分」的后处理
    if options.format == OutputFormat::Rar {
        // rar 自己递归收目录，这里先按同样口径估一遍体积再问空间
        plico_core::space::ensure_space(
            archive.parent().unwrap_or_else(|| Path::new(".")),
            plico_core::space::create_estimate(measure_bytes(
                sources,
                options.exclude_mac,
                &options.exclude,
            )),
        )?;
        let mut report =
            crate::rar_cli::write_with_rar(archive, sources, options, on_progress, should_cancel)?;
        if options.verify {
            let password = options.password.as_deref().filter(|p| !p.is_empty());
            if let Err(err) = crate::verify(&report.dest, password, &mut |_| {}, should_cancel) {
                for output in &report.outputs {
                    let _ = fs::remove_file(output);
                }
                return Err(err);
            }
        }
        if options.delete_source {
            for source in sources {
                if remove_source(source).is_ok() {
                    report.deleted += 1;
                }
            }
        }
        return Ok(report);
    }

    // 绝不覆盖已有文件：同名时落为 `p3src (1).zip`
    let archive = resolve_output_path(archive);
    let archive = archive.as_path();

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut report = CreateReport {
        dest: archive.to_path_buf(),
        ..CreateReport::default()
    };

    // 跟随链接时用来挡环：已进过的目录不再进第二次
    let mut visited: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for source in sources {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        let root_name = source
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .ok_or_else(|| PlicoError::Other(format!("路径没有文件名：{}", source.display())))?;
        collect(
            source,
            &root_name,
            &mut candidates,
            &mut report.skipped,
            options.exclude_mac,
            &options.exclude,
            options.symlinks,
            &mut visited,
            0,
        )?;
    }

    let bytes_total: u64 = candidates.iter().map(|c| size_of(&c.source)).sum();
    let files_total = candidates.iter().filter(|c| !c.is_dir).count();

    // 空间预检放在建目录之前：装不下就没必要留下空目录
    plico_core::space::ensure_space(
        archive.parent().unwrap_or_else(|| Path::new(".")),
        plico_core::space::create_estimate(bytes_total),
    )?;

    if let Some(parent) = archive.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    // 7z 写入默认交给 7zz：多核 LZMA2 + BCJ，比内置的单线程 sevenz-rust 快且压得更紧。
    // 找不到 7zz 才退回内置 writer（加密/固实/保留链接那时会直接报错，因为内置做不到）
    let use_7zz = options.format == OutputFormat::SevenZ
        && crate::sevenzip_cli::find_7zz().is_some();
    if options.symlinks == SymlinkPolicy::Store
        && !matches!(options.format, OutputFormat::SevenZ | OutputFormat::Rar)
    {
        return Err(PlicoError::Other(
            "只有 7z 与 rar 能保留符号链接，其他格式请选「跳过」或「跟随目标」".to_string(),
        ));
    }

    if options.password.as_deref().map(|p| !p.is_empty()).unwrap_or(false)
        && !options.format.supports_password()
    {
        return Err(PlicoError::Other(format!(
            "{} 不支持加密写入，请改选 zip",
            options.format.as_str()
        )));
    }

    let result = if use_7zz {
        crate::sevenzip_cli::write_with_7zz(
            archive,
            sources,
            &candidates,
            report.skipped,
            options,
            on_progress,
            should_cancel,
        )
    } else {
    match options.format {
        OutputFormat::SevenZ => write_7z(
            archive,
            &candidates,
            options,
            files_total,
            bytes_total,
            &mut report,
            on_progress,
            should_cancel,
        ),
        OutputFormat::Zip => write_zip(
            archive,
            &candidates,
            options,
            files_total,
            bytes_total,
            &mut report,
            on_progress,
            should_cancel,
        ),
        // 单文件流与 RAR 都在上面分流了，走到这里说明逻辑被改坏了
        OutputFormat::Gz
        | OutputFormat::Bz2
        | OutputFormat::Xz
        | OutputFormat::Zstd
        | OutputFormat::Lzma
        | OutputFormat::Lzip
        | OutputFormat::Brotli
        | OutputFormat::Lz4
        | OutputFormat::Rar => Err(PlicoError::Other(
            "单文件流与 RAR 应由各自的 writer 处理".to_string(),
        )),
        OutputFormat::Tar
        | OutputFormat::TarGz
        | OutputFormat::TarBz2
        | OutputFormat::TarXz
        | OutputFormat::TarZst => write_tar(
            archive,
            &candidates,
            options,
            files_total,
            bytes_total,
            &mut report,
            on_progress,
            should_cancel,
        ),
    }
    };

    if let Err(err) = &result {
        // 取消或失败都不能留下半截归档
        let _ = fs::remove_file(archive);
        if matches!(err, PlicoError::Cancelled) {
            return Err(PlicoError::Cancelled);
        }
        return result.map(|_| CreateReport::default());
    }

    let mut report = result?;

    // 自检放在切分之前：对整包跑一遍读取，任何条目读不出来就整单失败
    // （走 7zz 的那条已经在 writer 里验过了，这里不重复跑）
    if options.verify && !use_7zz {
        let password = options.password.as_deref().filter(|p| !p.is_empty());
        match crate::verify(archive, password, &mut |_| {}, should_cancel) {
            Ok(_) => {}
            Err(err) => {
                let _ = fs::remove_file(archive);
                return Err(err);
            }
        }
    }

    if let Some(size) = options.split.filter(|size| *size > 0) {
        let parts = split_archive(archive, size)?;
        report.parts = parts;
        report.dest = PathBuf::from(format!("{}.{:03}", archive.display(), 1));
        report.outputs = (1..=parts)
            .map(|i| PathBuf::from(format!("{}.{:03}", archive.display(), i)))
            .collect();
    } else {
        report.dest = archive.to_path_buf();
        report.outputs = vec![archive.to_path_buf()];
    }

    // 删源放在最后：前面任何一步失败都不会走到这里，宁可留着源也不能丢
    if options.delete_source && !report.outputs.is_empty() {
        for source in sources {
            if remove_source(source).is_ok() {
                report.deleted += 1;
            }
        }
    }
    Ok(report)
}

fn remove_source(path: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// 把刚写好的归档按 `size` 字节切成 `xxx.001`、`xxx.002`…，然后删掉原文件。
///
/// 不用 PKZIP 的多卷格式：那个要改 central directory 的分卷标记，zip crate 不支持，
/// 而且只有部分工具认。切成连续段更好解释——把各段按序拼回去就是原归档。
fn split_archive(archive: &Path, size: u64) -> Result<usize> {
    match split_into_parts(archive, size) {
        Ok(parts) => {
            fs::remove_file(archive)?;
            Ok(parts)
        }
        Err(err) => {
            // 切到一半失败：已经落盘的 `.001/.002…` 也要一起删掉，
            // 否则用户看到一堆补不回来的残卷，比整个失败还糟
            for index in 1..=9999usize {
                let path = PathBuf::from(format!("{}.{index:03}", archive.display()));
                if !path.exists() {
                    break;
                }
                let _ = fs::remove_file(path);
            }
            Err(err)
        }
    }
}

fn split_into_parts(archive: &Path, size: u64) -> Result<usize> {
    let mut source = File::open(archive)?;
    let total = source.metadata()?.len();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut index = 1usize;
    let mut in_part = 0u64;
    let mut part: Option<File> = None;

    loop {
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        let mut offset = 0usize;
        while offset < read {
            if part.is_none() {
                let path = PathBuf::from(format!("{}.{index:03}", archive.display()));
                part = Some(File::create(path)?);
                index += 1;
                in_part = 0;
            }
            let space = (size - in_part) as usize;
            let take = space.min(read - offset);
            if let Some(mut file) = part.take() {
                file.write_all(&buffer[offset..offset + take])?;
                in_part += take as u64;
                if in_part >= size {
                    file.sync_all()?;
                } else {
                    part = Some(file);
                }
            }
            offset += take;
        }
    }
    // 空归档也要留一段，否则产物直接消失
    if index == 1 && total == 0 {
        File::create(format!("{}.001", archive.display()))?;
        index = 2;
    }
    drop(part);
    Ok(index - 1)
}

#[allow(clippy::too_many_arguments)]
fn write_zip(
    archive: &Path,
    candidates: &[Candidate],
    options: &CreateOptions,
    files_total: usize,
    bytes_total: u64,
    report: &mut CreateReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    // 加密与否都走并行版：zip 的 AES 是逐条目独立的（每条目一个 salt、一套派生密钥），
    // 自己按 AE-2 把「salt + 校验值 + 密文 + 认证码」拼出来就能照样并行。
    // PLICO_ZIP_SERIAL=1 走老的单线程库实现，留着做 A/B 对照。
    let serial = std::env::var_os("PLICO_ZIP_SERIAL").is_some();
    if !serial {
        let mut entries: Vec<crate::zip_parallel::EntrySpec> = candidates
            .iter()
            .map(|item| crate::zip_parallel::EntrySpec {
                data: None,
                name: if item.is_dir {
                    format!("{}/", item.name)
                } else {
                    item.name.clone()
                },
                source: item.source.clone(),
                mode: if options.preserve_mode {
                    item.mode
                } else if item.is_dir {
                    0o755
                } else {
                    0o644
                },
                mtime: item.mtime.map(|secs| secs as i64),
                is_dir: item.is_dir,
                is_metadata: false,
            })
            .collect();
        let password = options.password.as_deref().filter(|p| !p.is_empty());
        // 加密包不写 AppleDouble：libarchive（访达、ditto、bsdtar 同一个引擎）
        // 读到加密的 `._name` 元数据条目会报 "Unsupported ZIP compression method
        // (aes)" 并把退出码变成 1；而 `._name` 若明文塞进加密包，文件名又会通过
        // `__MACOSX/` 这棵树泄出去。两头都不划算，加密时就不带元数据。
        if options.keep_xattrs && password.is_none() {
            append_apple_double(&mut entries, candidates);
        }
        return crate::zip_parallel::write_parallel(
            archive,
            &entries,
            options.level,
            options.threads,
            password,
            files_total,
            bytes_total,
            report,
            on_progress,
            should_cancel,
        );
    }

    let file = File::create(archive)?;
    let mut zip = zip::ZipWriter::new(file);
    let method = if options.level == 0 {
        zip::CompressionMethod::Stored
    } else {
        zip::CompressionMethod::Deflated
    };

    let mut last = std::time::Instant::now();
    for item in candidates {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }

        let mut opts = zip::write::SimpleFileOptions::default()
            .compression_method(method)
            .large_file(true);
        // 不带时间的话 zip 里每条都是库默认的 1980-01-01，解出来全一样
        if let Some(dt) = item.mtime.and_then(|secs| crate::zip_time::unix_to_msdos(secs as i64)) {
            opts = opts.last_modified_time(dt);
        }
        if options.preserve_mode {
            opts = opts.unix_permissions(item.mode);
        }
        if let Some(password) = options.password.as_deref().filter(|p| !p.is_empty()) {
            // AES-256 是 zip 里唯一还算安全的选项；ZipCrypto 已可被明文攻击，不再提供
            opts = opts.with_aes_encryption(zip::AesMode::Aes256, password);
        }

        if item.is_dir {
            opts = opts.last_modified_time(
                item.mtime
                    .and_then(|secs| crate::zip_time::unix_to_msdos(secs as i64))
                    .unwrap_or(zip::DateTime::default()),
            );
            zip.add_directory(format!("{}/", item.name), opts)
                .map_err(|e| PlicoError::Other(e.to_string()))?;
            continue;
        }

        zip.start_file(&item.name, opts)
            .map_err(|e| PlicoError::Other(e.to_string()))?;

        let mut source = File::open(&item.source)?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            let read = source.read(&mut buf)?;
            if read == 0 {
                break;
            }
            zip.write_all(&buf[..read])?;
            report.bytes += read as u64;
            if last.elapsed() >= std::time::Duration::from_millis(80) {
                last = std::time::Instant::now();
                on_progress(Progress {
                    files_done: report.files,
                    files_total,
                    bytes_done: report.bytes,
                    bytes_total,
                    current: item.name.clone(),
                });
            }
        }
        report.files += 1;
    }

    let mut finished = report.clone();
    finished.files = report.files;
    zip.finish().map_err(|e| PlicoError::Other(e.to_string()))?;
    on_progress(Progress {
        files_done: finished.files,
        files_total,
        bytes_done: finished.bytes,
        bytes_total: bytes_total.max(finished.bytes),
        current: String::new(),
    });
    Ok(finished)
}

/// 7z 写入。sevenz-rust 0.6 只提供 LZMA2，没有 AES 写入，所以加密走 zip。
#[allow(clippy::too_many_arguments)]
fn write_7z(
    archive: &Path,
    candidates: &[Candidate],
    _options: &CreateOptions,
    files_total: usize,
    bytes_total: u64,
    report: &mut CreateReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    let map = |e: sevenz_rust::Error| PlicoError::Other(e.to_string());
    let mut writer = sevenz_rust::SevenZWriter::create(archive).map_err(map)?;
    let mut last = std::time::Instant::now();

    for item in candidates {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }

        let mut entry =
            sevenz_rust::SevenZArchiveEntry::from_path(&item.source, item.name.clone());
        if item.is_dir {
            // 目录条目没有内容流，只留个空壳占位
            entry.has_stream = false;
            entry.size = 0;
            entry.is_directory = true;
            writer
                .push_archive_entry::<&[u8]>(entry, None)
                .map_err(map)?;
            continue;
        }
        entry.has_stream = true;
        entry.size = size_of(&item.source);

        let mut reader = CancelReader {
            inner: File::open(&item.source)?,
            should_cancel,
            on_chunk: &mut |chunk| {
                report.bytes += chunk;
                if last.elapsed() >= std::time::Duration::from_millis(80) {
                    last = std::time::Instant::now();
                    on_progress(Progress {
                        files_done: report.files,
                        files_total,
                        bytes_done: report.bytes,
                        bytes_total,
                        current: item.name.clone(),
                    });
                }
            },
        };

        let pushed = writer.push_archive_entry::<&mut CancelReader<'_>>(entry, Some(&mut reader));
        if let Err(err) = pushed {
            // 取消在读取层表现为 io 错误，回到这里换成 Cancelled 语义
            if should_cancel() {
                return Err(PlicoError::Cancelled);
            }
            return Err(map(err));
        }
        report.files += 1;
    }

    writer
        .finish()
        .map_err(|e| PlicoError::Other(e.to_string()))?;

    on_progress(Progress {
        files_done: report.files,
        files_total,
        bytes_done: report.bytes,
        bytes_total: bytes_total.max(report.bytes),
        current: String::new(),
    });
    Ok(report.clone())
}

/// 7z 写入不能中途打断，只能在读文件时抛错把上游的 push 顶回来。
struct CancelReader<'a> {
    inner: File,
    should_cancel: &'a dyn Fn() -> bool,
    on_chunk: &'a mut dyn FnMut(u64),
}

impl Read for CancelReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if (self.should_cancel)() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "已取消",
            ));
        }
        let n = self.inner.read(buf)?;
        if n > 0 {
            (self.on_chunk)(n as u64);
        }
        Ok(n)
    }
}

/// 按格式套一层压缩器。返回 `Box<dyn Write>`，下游 tar::Builder 不必关心是哪一种。
fn tar_sink(file: File, format: OutputFormat, level: u32) -> Result<Box<dyn Write>> {
    let level = level.min(9);
    Ok(match format {
        OutputFormat::Tar => Box::new(file),
        OutputFormat::TarGz | OutputFormat::Gz => {
            Box::new(GzEncoder::new(file, Compression::new(level)))
        }
        OutputFormat::TarBz2 | OutputFormat::Bz2 => {
            Box::new(Bz2Encoder::new(file, Bz2Compression::new(level)))
        }
        OutputFormat::TarXz | OutputFormat::Xz => Box::new(XzEncoder::new(file, level)),
        OutputFormat::TarZst | OutputFormat::Zstd => Box::new(
            zstd::stream::write::Encoder::new(file, level as i32).map_err(PlicoError::Io)?,
        ),
        _ => return Err(PlicoError::Other(format!("{} 不是 tar 家族", format.as_str()))),
    })
}

#[allow(clippy::too_many_arguments)]
fn write_tar(
    archive: &Path,
    candidates: &[Candidate],
    options: &CreateOptions,
    files_total: usize,
    bytes_total: u64,
    report: &mut CreateReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<CreateReport> {
    let file = File::create(archive)?;
    let mut builder = tar::Builder::new(tar_sink(file, options.format, options.level)?);
    append_all(
        &mut builder,
        candidates,
        options,
        files_total,
        bytes_total,
        report,
        on_progress,
        should_cancel,
    )?;
    // 取回编码器并显式 flush + drop：gz/bz2/xz/zstd 都是在 finish 时写尾部校验的
    let mut sink = builder.into_inner().map_err(PlicoError::Io)?;
    sink.flush()?;
    drop(sink);

    on_progress(Progress {
        files_done: report.files,
        files_total,
        bytes_done: report.bytes,
        bytes_total: bytes_total.max(report.bytes),
        current: String::new(),
    });
    Ok(report.clone())
}

#[allow(clippy::too_many_arguments)]
fn append_all<W: Write>(
    builder: &mut tar::Builder<W>,
    candidates: &[Candidate],
    options: &CreateOptions,
    files_total: usize,
    bytes_total: u64,
    report: &mut CreateReport,
    on_progress: &mut dyn FnMut(Progress),
    should_cancel: &dyn Fn() -> bool,
) -> Result<()> {
    let mut last = std::time::Instant::now();
    for item in candidates {
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }

        if item.is_dir {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(if options.preserve_mode { item.mode } else { 0o755 });
            header.set_mtime(item.mtime.unwrap_or(0));
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{}/", item.name), std::io::empty())
                .map_err(PlicoError::Io)?;
            continue;
        }

        if options.keep_xattrs {
            let attrs = crate::xattr::read(&item.source);
            if !attrs.is_empty() {
                let keys: Vec<(String, &[u8])> = attrs
                    .iter()
                    .map(|(name, value)| {
                        (format!("SCHILY.xattr.{name}"), value.as_slice())
                    })
                    .collect();
                builder
                    .append_pax_extensions(
                        keys.iter().map(|(k, v)| (k.as_str(), *v)),
                    )
                    .map_err(PlicoError::Io)?;
            }
        }

        let mut header = tar::Header::new_gnu();
        header.set_size(size_of(&item.source));
        header.set_mode(if options.preserve_mode { item.mode } else { 0o644 });
        header.set_mtime(item.mtime.unwrap_or(0));
        header.set_cksum();

        let mut source = File::open(&item.source)?;
        let mut tracked = ProgressReader {
            inner: &mut source,
            on_chunk: &mut |chunk| {
                report.bytes += chunk;
                if last.elapsed() >= std::time::Duration::from_millis(80) {
                    last = std::time::Instant::now();
                    on_progress(Progress {
                        files_done: report.files,
                        files_total,
                        bytes_done: report.bytes,
                        bytes_total,
                        current: item.name.clone(),
                    });
                }
            },
        };
        builder
            .append_data(&mut header, &item.name, &mut tracked)
            .map_err(PlicoError::Io)?;
        report.files += 1;
    }
    Ok(())
}

/// 给每个带扩展属性的文件补一条 `__MACOSX/…/._name` 的 AppleDouble 条目。
///
/// 这是 macOS 归档实用工具、ditto、bsdtar 共用的约定：解包方看到 `._x` 就知道
/// 那是 `x` 的元数据，普通工具则把它当普通小文件忽略掉。
fn append_apple_double(
    entries: &mut Vec<crate::zip_parallel::EntrySpec>,
    candidates: &[Candidate],
) {
    // macOS 认 `__MACOSX/` 这套约定要靠目录条目本身在场：只放 `._name` 而不放
    // `__MACOSX/` 目录，ditto / 归档实用工具会把 `._name` 当成普通文件去解，
    // 撞名后报 "File exists" 且属性不还原（实测如此）。
    let mut sidecar_dirs: Vec<String> = vec!["__MACOSX/".to_string()];
    let mut sidecars = Vec::new();
    for item in candidates.iter().filter(|item| !item.is_dir) {
        let attrs = crate::xattr::read(&item.source);
        if attrs.is_empty() {
            continue;
        }
        let payload = crate::xattr::build_apple_double(&attrs);
        let (dir, base) = match item.name.rfind('/') {
            Some(at) => (&item.name[..at + 1], &item.name[at + 1..]),
            None => ("", item.name.as_str()),
        };
        if !dir.is_empty() {
            // 有子目录时补 `__MACOSX/src/` 这类目录条目，保持与 ditto 同构
            let mut prefix = String::from("__MACOSX/");
            for segment in dir.split('/').filter(|part| !part.is_empty()) {
                prefix.push_str(segment);
                prefix.push('/');
                if !sidecar_dirs.contains(&prefix) {
                    sidecar_dirs.push(prefix.clone());
                }
            }
        }
        sidecars.push(crate::zip_parallel::EntrySpec {
            name: format!("__MACOSX/{dir}._{base}"),
            source: item.source.clone(),
            data: Some(payload),
            mode: 0o644,
            mtime: item.mtime.map(|secs| secs as i64),
            is_dir: false,
            is_metadata: true,
        });
    }
    // 目录先于目录里的记录：ditto 是按顺序建树的，目录条目排后面会被当成
    // 已存在文件冲掉
    let mut extra: Vec<crate::zip_parallel::EntrySpec> = sidecar_dirs
        .into_iter()
        .map(|dir| crate::zip_parallel::EntrySpec {
            name: dir,
            source: std::path::PathBuf::new(),
            data: Some(Vec::new()),
            mode: 0o40755,
            // 这里给个当下时间：留空会落到 DOS 时间 1980-01-01，归档工具里很难看
            mtime: Some(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0),
            ),
            is_dir: true,
            is_metadata: true,
        })
        .collect();
    extra.extend(sidecars);
    entries.extend(extra);
}

/// 边读边统计进度的适配器，tar 的 append_data 只接受 Read。
struct ProgressReader<'a> {
    inner: &'a mut File,
    on_chunk: &'a mut dyn FnMut(u64),
}

impl Read for ProgressReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            (self.on_chunk)(n as u64);
        }
        Ok(n)
    }
}

/// 打包时应该跳过的系统元数据。带 `*` 的按前缀匹配。
fn is_mac_junk(name: &str) -> bool {
    matches!(
        name,
        ".DS_Store"
            | "__MACOSX"
            | ".Spotlight-V100"
            | ".Trashes"
            | ".fseventsd"
            | ".TemporaryItems"
            | ".DocumentRevisions-V100"
            | ".AppleDouble"
    ) || name.starts_with("._")
}

/// 排除规则是否命中。`*` 匹配任意多字符、`?` 匹配单字符，其余按字面比。
///
/// 三种口径任意命中即排除：整条相对路径（`a/b/log.txt`）、文件名（`log.txt`）、
/// 以及路径里的任意一段（`node_modules`）。用户写「某个目录名」时不用带 `*`。
pub fn is_excluded(name: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let base = name.rsplit('/').next().unwrap_or(name);
    patterns.iter().any(|pattern| {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            return false;
        }
        glob_match(pattern, name)
            || glob_match(pattern, base)
            || name.split('/').any(|seg| glob_match(pattern, seg))
    })
}

/// 极简通配：回溯版，模式串都很短，性能不是问题。
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// 跟随链接时的最大深度，挡住互相指向的链接链。
const MAX_FOLLOW_DEPTH: usize = 64;

fn collect(
    path: &Path,
    name: &str,
    out: &mut Vec<Candidate>,
    skipped: &mut usize,
    exclude_mac: bool,
    exclude: &[String],
    symlinks: SymlinkPolicy,
    visited: &mut std::collections::HashSet<PathBuf>,
    depth: usize,
) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    let file_type = meta.file_type();

    // 符号链接：默认不碰——既可能成环，也可能把归档外的文件打包出去
    let meta = if file_type.is_symlink() {
        match symlinks {
            SymlinkPolicy::Skip | SymlinkPolicy::Store => {
                *skipped += 1;
                return Ok(());
            }
            SymlinkPolicy::Follow => match fs::metadata(path) {
                Ok(target) => target,
                // 断链：跟不过去，算跳过
                Err(_) => {
                    *skipped += 1;
                    return Ok(());
                }
            },
        }
    } else {
        meta
    };
    let file_type = meta.file_type();

    if file_type.is_dir() {
        if depth >= MAX_FOLLOW_DEPTH {
            *skipped += 1;
            return Ok(());
        }
        // 用规范路径挡环：只挡祖辈，出来就摘掉，否则真目录会被同一个链接先"占位"而漏掉
        let canonical = fs::canonicalize(path).ok();
        if let Some(key) = &canonical {
            if !visited.insert(key.clone()) {
                *skipped += 1;
                return Ok(());
            }
        }
        // 先把目录本身写成一个条目：空目录否则会整个消失，目录的 mtime 也没处存
        out.push(Candidate {
            name: name.to_string(),
            source: path.to_path_buf(),
            mode: unix_mode(&meta),
            mtime: meta.modified().ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            is_dir: true,
        });

        let mut children: Vec<_> = fs::read_dir(path)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let child_path = child.path();
            let child_name = child.file_name().to_string_lossy().to_string();
            if exclude_mac && is_mac_junk(&child_name) {
                continue;
            }
            let child_rel = format!("{name}/{child_name}");
            if is_excluded(&child_rel, exclude) {
                *skipped += 1;
                continue;
            }
            collect(
                &child_path,
                &child_rel,
                out,
                skipped,
                exclude_mac,
                exclude,
                symlinks,
                visited,
                depth + 1,
            )?;
        }
        if let Some(key) = canonical {
            visited.remove(&key);
        }
        return Ok(());
    }
    if !file_type.is_file() {
        *skipped += 1;
        return Ok(());
    }

    out.push(Candidate {
        name: name.to_string(),
        source: path.to_path_buf(),
        mode: unix_mode(&meta),
        mtime: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
        is_dir: false,
    });
    Ok(())
}

#[cfg(unix)]
fn unix_mode(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode()
}

#[cfg(not(unix))]
fn unix_mode(_meta: &fs::Metadata) -> u32 {
    0o644
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// 递归量一遍源有多大，只给空间预检用（rar 分支不建候选表，但同样要问空间）。
///
/// 不跟随符号链接：链接按「几乎不占空间」算，估小了也不会误报空间不足。
fn measure_bytes(sources: &[PathBuf], exclude_mac: bool, exclude: &[String]) -> u64 {
    let mut visited = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    let mut skipped = 0usize;
    for source in sources {
        let Some(root) = source.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        let _ = collect(
            source,
            &root,
            &mut candidates,
            &mut skipped,
            exclude_mac,
            exclude,
            SymlinkPolicy::Skip,
            &mut visited,
            0,
        );
    }
    candidates
        .iter()
        .filter(|c| !c.is_dir)
        .map(|c| size_of(&c.source))
        .sum()
}