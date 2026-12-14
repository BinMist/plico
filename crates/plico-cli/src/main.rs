use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use plico_core::{ArchiveReader, ConflictPolicy, ExtractOptions};

/// JSON 输出结构带 schema 版本号：新增字段不算破坏性变更，
/// 删改字段才升版本（见 docs/dev-plan.md 第 4 节）。
const JSON_SCHEMA: u32 = 1;

#[derive(Copy, Clone, ValueEnum)]
enum CliConflict {
    Overwrite,
    Skip,
    Rename,
}

impl From<CliConflict> for ConflictPolicy {
    fn from(value: CliConflict) -> Self {
        match value {
            CliConflict::Overwrite => ConflictPolicy::Overwrite,
            CliConflict::Skip => ConflictPolicy::Skip,
            CliConflict::Rename => ConflictPolicy::Rename,
        }
    }
}

#[derive(Parser)]
#[command(name = "plic", version, about = "Plico · 压缩与归档")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// `5M` / `500K` / `1048576` → 字节数。给分割用的，别让用户算乘法。
fn parse_size(raw: &str) -> Result<u64, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("分卷大小不能为空".to_string());
    }
    let (digits, factor) = match text.chars().last().unwrap().to_ascii_lowercase() {
        'k' => (&text[..text.len() - 1], 1024u64),
        'm' => (&text[..text.len() - 1], 1024 * 1024),
        'g' => (&text[..text.len() - 1], 1024 * 1024 * 1024),
        _ => (text, 1),
    };
    let value: u64 = digits
        .trim()
        .parse()
        .map_err(|_| format!("看不懂的分卷大小：{raw}"))?;
    if value == 0 {
        return Err("分卷大小必须大于 0".to_string());
    }
    Ok(value * factor)
}

#[derive(Subcommand)]
enum Command {
    /// 创建归档
    #[command(alias = "a")]
    Add {
        archive: PathBuf,
        #[arg(required = true)]
        sources: Vec<PathBuf>,
        /// 输出格式：zip / 7z / rar / tar / tar.gz / tar.bz2 / tar.xz / tar.zst / gz / bz2 / xz / zst，
        /// 默认按归档扩展名推断
        #[arg(long, value_name = "FORMAT")]
        format: Option<String>,
        /// 压缩等级 0–9，0 表示只存储不压缩
        #[arg(long, default_value_t = 6)]
        level: u32,
        /// 加密密码（zip 用 AES-256，7z 用 AES-256，rar 用 -p / -hp）
        #[arg(short = 'p', long)]
        password: Option<String>,
        /// 分卷大小，如 5M / 500K；7z / zip 产物为 xxx.001…，rar 为 xxx.part1.rar…
        #[arg(long, value_name = "SIZE", value_parser = parse_size)]
        split: Option<u64>,
        /// 不跳过 .DS_Store / ._* / __MACOSX，默认是跳过的
        #[arg(long)]
        keep_mac: bool,
        /// 归档写成功后删除源（不可恢复）
        #[arg(long)]
        delete_source: bool,
        /// 每个源单独打一个包，而不是合成一个
        #[arg(long)]
        each: bool,
        /// 写完后回读校验产物，不通过则报错并删掉
        #[arg(long)]
        verify: bool,
        /// 7z 固实压缩（-ms=on），产物更小、压缩更慢
        #[arg(long)]
        solid: bool,
        /// 连文件名一起加密（7z 的 -mhe=on / rar 的 -hp），需要同时给密码
        #[arg(long)]
        encrypt_header: bool,
        /// 符号链接：skip 跳过（默认）/ store 保留链接（仅 7z 与 rar）/ follow 跟随目标
        #[arg(long, value_name = "POLICY", default_value = "skip")]
        symlinks: String,
        /// 压缩线程数上限，0 交给引擎（7z 吃满核数）
        #[arg(long, default_value_t = 0)]
        threads: u32,
        /// 排除规则，可重复：`--exclude '*.log' --exclude node_modules`
        #[arg(long = "exclude", value_name = "PATTERN")]
        exclude: Vec<String>,
    },
    /// 单文件压缩，直接产出 .gz / .bz2 / .xz / .zst
    #[command(alias = "c")]
    Compress {
        /// 产物文件名，扩展名决定编码器
        archive: PathBuf,
        /// 要压的文件（只能一个；文件夹请用 tar.gz）
        #[arg(required = true)]
        source: PathBuf,
        /// 压缩等级 0–9
        #[arg(long, default_value_t = 6)]
        level: u32,
        /// 压缩成功后删除源（不可恢复）
        #[arg(long)]
        delete_source: bool,
        /// 写完后回读校验产物
        #[arg(long)]
        verify: bool,
    },
    /// 解压归档
    #[command(alias = "x")]
    Extract {
        archive: PathBuf,
        #[arg(short = 'C', long = "dir")]
        dir: Option<PathBuf>,
        /// 目标已存在时：overwrite 覆盖 / skip 跳过 / rename 保留两份
        #[arg(long, value_enum, default_value = "rename")]
        conflict: CliConflict,
        #[arg(short = 'p', long)]
        password: Option<String>,
        /// 只解压指定条目，可重复；不传表示整包解压
        #[arg(long, value_name = "PATH")]
        entry: Vec<String>,
    },
    /// 输出单个条目的内容到 stdout（文本预览、管道处理）
    #[command(alias = "p")]
    Preview {
        archive: PathBuf,
        entry: String,
        #[arg(short = 'p', long)]
        password: Option<String>,
        /// 最多输出多少字节，默认 8MB
        #[arg(long, default_value_t = 8 * 1024 * 1024)]
        limit: usize,
    },
    /// 列出归档内容
    #[command(alias = "l")]
    List {
        archive: PathBuf,
        #[arg(long)]
        json: bool,
        /// 加密头的 7z（-mhe=on）不给密码连条目名都读不出来
        #[arg(short = 'p', long)]
        password: Option<String>,
    },
    /// 校验归档完整性
    #[command(alias = "t")]
    Test {
        archive: PathBuf,
        #[arg(short = 'p', long)]
        password: Option<String>,
    },
    /// 查看归档信息
    #[command(alias = "i")]
    Info {
        archive: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            // 错误一律走 stderr，保证 stdout 只有数据。
            eprintln!("plic: {err}");
            ExitCode::from(err.exit_code() as u8)
        }
    }
}

fn run(cli: Cli) -> plico_core::Result<ExitCode> {
    match cli.command {
        Command::List { archive, json, password } => {
            let reader = plico_formats::open_with_password(&archive, password.as_deref())?;
            if json {
                print_json(&serde_json::json!({
                    "schema": JSON_SCHEMA,
                    "format": reader.info().format,
                    "entries": reader.entries(),
                }))?;
            } else {
                print_table(reader.as_ref());
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Info { archive, json } => {
            let reader = plico_formats::open(&archive)?;
            let info = reader.info();
            if json {
                print_json(&serde_json::json!({
                    "schema": JSON_SCHEMA,
                    "format": info.format,
                    "entryCount": info.entry_count,
                    "totalSize": info.total_size,
                    "totalCompressed": info.total_compressed,
                    "ratio": (info.ratio() * 100.0).round() / 100.0,
                    "encrypted": info.encrypted,
                }))?;
            } else {
                println!("格式      {}", info.format);
                println!("条目      {}", info.entry_count);
                println!("原始大小  {}", human_size(info.total_size));
                println!("压缩后    {}", human_size(info.total_compressed));
                println!("压缩比    {:.2}x", info.ratio());
                println!("加密      {}", if info.encrypted { "是" } else { "否" });
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Extract {
            archive,
            dir,
            conflict,
            password,
            entry,
        } => {
            let dest = dir.unwrap_or_else(|| {
                archive
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."))
                    .to_path_buf()
            });
            let mut options = ExtractOptions::new(&dest);
            options.conflict = conflict.into();
            options.password = password;
            options.only = if entry.is_empty() { None } else { Some(entry) };

            // 进度只走 stderr，且限频 10Hz；stdout 留给数据
            let mut last = Instant::now();
            let mut progress = |p: plico_core::Progress| {
                if last.elapsed() < Duration::from_millis(100) {
                    return;
                }
                last = Instant::now();
                let pct = if p.bytes_total == 0 {
                    0.0
                } else {
                    p.bytes_done as f64 / p.bytes_total as f64 * 100.0
                };
                eprint!(
                    "\r{:>5.1}%  {} / {}  {}",
                    pct,
                    p.files_done,
                    p.files_total,
                    truncate(&p.current, 40)
                );
            };

            let outcome = plico_formats::extract(&archive, &options, &mut progress, &|| false);
            eprintln!();
            let report = outcome?;
            eprintln!(
                "已解压 {} 个文件到 {}（跳过 {}，不合法条目 {}）",
                report.files,
                dest.display(),
                report.skipped,
                report.unsafe_entries
            );
            Ok(ExitCode::SUCCESS)
        }
        Command::Compress {
            archive,
            source,
            level,
            delete_source,
            verify,
        } => {
            use plico_formats::{CreateOptions, OutputFormat};

            let format = OutputFormat::from_path(&archive);
            if !format.is_single_stream() {
                return Err(plico_core::PlicoError::Other(format!(
                    "{} 不是单文件流格式，请用 .gz / .bz2 / .xz / .zst；要打包多个文件请用 plic a",
                    archive.display()
                )));
            }

            let mut options = CreateOptions {
                format,
                level: level.min(9),
                delete_source,
                verify,
                ..CreateOptions::default()
            };
            options.preserve_mode = true;

            let mut last = Instant::now();
            let mut progress = |p: plico_core::Progress| {
                if last.elapsed() < Duration::from_millis(100) {
                    return;
                }
                last = Instant::now();
                let pct = if p.bytes_total == 0 {
                    100.0
                } else {
                    p.bytes_done as f64 / p.bytes_total as f64 * 100.0
                };
                eprint!("\r{:>5.1}%  {}", pct, truncate(&p.current, 40));
            };

            let report = plico_formats::create(
                &archive,
                std::slice::from_ref(&source),
                &options,
                &mut progress,
                &|| false,
            )?;
            eprintln!();
            if report.dest != archive {
                eprintln!("同名已存在，改存为 {}", report.dest.display());
            }
            let packed = std::fs::metadata(&report.dest).map(|m| m.len()).unwrap_or(0);
            eprintln!(
                "已创建 {}（原始 {} → {}）",
                report.dest.display(),
                human_size(report.bytes),
                human_size(packed)
            );
            if report.deleted > 0 {
                eprintln!("已删除源文件（不可恢复）");
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Add {
            archive,
            sources,
            format,
            level,
            password,
            split,
            keep_mac,
            delete_source,
            each,
            verify,
            solid,
            encrypt_header,
            symlinks,
            threads,
            exclude,
        } => {
            use plico_formats::{CreateOptions, OutputFormat, SymlinkPolicy};

            let symlinks = match symlinks.as_str() {
                "skip" => SymlinkPolicy::Skip,
                "store" => SymlinkPolicy::Store,
                "follow" => SymlinkPolicy::Follow,
                other => {
                    return Err(plico_core::PlicoError::Other(format!(
                        "--symlinks 只认 skip / store / follow，收到 {other}"
                    )))
                }
            };

            let output_format = match format.as_deref() {
                Some("zip") => OutputFormat::Zip,
                Some("7z") => OutputFormat::SevenZ,
                Some("rar") => OutputFormat::Rar,
                Some("tar") => OutputFormat::Tar,
                Some("tar.gz") | Some("tgz") => OutputFormat::TarGz,
                Some("tar.bz2") | Some("tbz2") => OutputFormat::TarBz2,
                Some("tar.xz") | Some("txz") => OutputFormat::TarXz,
                Some("tar.zst") | Some("tzst") => OutputFormat::TarZst,
                Some("gz") => OutputFormat::Gz,
                Some("bz2") => OutputFormat::Bz2,
                Some("xz") => OutputFormat::Xz,
                Some("zst") => OutputFormat::Zstd,
                Some("lzma") => OutputFormat::Lzma,
                Some("lz") | Some("lzip") => OutputFormat::Lzip,
                Some("br") | Some("brotli") => OutputFormat::Brotli,
                Some("lz4") => OutputFormat::Lz4,
                Some(other) => {
                    return Err(plico_core::PlicoError::Unsupported(other.to_string()))
                }
                None => OutputFormat::from_path(&archive),
            };

            let mut options = CreateOptions {
                format: output_format,
                level,
                preserve_mode: true,
                password,
                split,
                exclude_mac: !keep_mac,
                delete_source,
                each,
                verify,
                solid,
                header_encryption: encrypt_header,
                symlinks,
                threads: (threads > 0).then_some(threads),
                exclude,
                ..CreateOptions::default()
            };
            options.level = level.min(9);

            let mut last = Instant::now();
            let mut progress = |p: plico_core::Progress| {
                if last.elapsed() < Duration::from_millis(100) {
                    return;
                }
                last = Instant::now();
                let pct = if p.bytes_total == 0 {
                    0.0
                } else {
                    p.bytes_done as f64 / p.bytes_total as f64 * 100.0
                };
                eprint!(
                    "\r{:>5.1}%  {} / {}  {}",
                    pct,
                    p.files_done,
                    p.files_total,
                    truncate(&p.current, 40)
                );
            };

            let report =
                plico_formats::create(&archive, &sources, &options, &mut progress, &|| false)?;
            eprintln!();
            if report.parts > 0 {
                eprintln!(
                    "已按 {} 分卷，共 {} 段",
                    human_size(options.split.unwrap_or(0)),
                    report.parts
                );
            } else if report.dest != archive && report.outputs.len() == 1 {
                eprintln!("同名已存在，改存为 {}", report.dest.display());
            }
            if report.outputs.len() > 1 {
                for output in &report.outputs {
                    eprintln!("  {}", output.display());
                }
                eprintln!(
                    "已创建 {} 个归档（{} 个文件，原始 {}，跳过 {}）",
                    report.outputs.len(),
                    report.files,
                    human_size(report.bytes),
                    report.skipped
                );
            } else {
                eprintln!(
                    "已创建 {}（{} 个文件，原始 {}，跳过 {}）",
                    report.dest.display(),
                    report.files,
                    human_size(report.bytes),
                    report.skipped
                );
            }
            if report.deleted > 0 {
                eprintln!("已删除 {} 个源（不可恢复）", report.deleted);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Preview {
            archive,
            entry,
            password,
            limit,
        } => {
            let reader = plico_formats::open(&archive)?;
            let bytes = reader.read_entry(&entry, Some(limit + 1), password.as_deref())?;
            let truncated = bytes.len() > limit;
            let mut out = std::io::stdout().lock();
            out.write_all(&bytes[..bytes.len().min(limit)])?;
            out.flush()?;
            if truncated {
                eprintln!("已截断到 {limit} 字节");
            }
            let _ = password;
            Ok(ExitCode::SUCCESS)
        }
        Command::Test { archive, password } => {
            let mut last = Instant::now();
            let mut progress = |p: plico_core::Progress| {
                if last.elapsed() < Duration::from_millis(100) {
                    return;
                }
                last = Instant::now();
                eprint!("\r读取 {}  {}", truncate(&p.current, 40), human_size(p.bytes_done));
            };
            let bytes = plico_formats::verify(
                &archive,
                password.as_deref(),
                &mut progress,
                &|| false,
            )?;
            eprintln!();
            eprintln!(
                "校验通过：{}（{}，{}）",
                archive.display(),
                human_size(bytes),
                plico_formats::detect_format(&archive)
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn print_json(value: &serde_json::Value) -> plico_core::Result<()> {
    println!(
        "{}",
        serde_json::to_string_pretty(value)
            .map_err(|e| plico_core::PlicoError::Other(e.to_string()))?
    );
    Ok(())
}

fn print_table(reader: &dyn ArchiveReader) {
    println!("{:<48} {:>12} {:>12}", "路径", "大小", "压缩后");
    for entry in reader.entries() {
        let name = if entry.is_dir {
            format!("{}/", entry.path)
        } else {
            entry.path.clone()
        };
        println!(
            "{:<48} {:>12} {:>12}",
            truncate(&name, 48),
            human_size(entry.size),
            if entry.compressed > 0 {
                human_size(entry.compressed)
            } else {
                "-".to_string()
            }
        );
    }
    let info = reader.info();
    println!();
    println!(
        "{} 个条目，原始 {}，压缩比 {:.2}x",
        info.entry_count,
        human_size(info.total_size),
        info.ratio()
    );
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{keep}…")
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}