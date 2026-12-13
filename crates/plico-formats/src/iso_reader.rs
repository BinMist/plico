//! ISO 9660 / UDF 镜像的只读访问，走随包的 `7zz`。
//!
//! 为什么不自己解析 ISO9660：它本身不难，但「各种 hybrid 盘 + Joliet + Rock Ridge + UDF」
//! 的组合才是真正的工作量，而 `7zz` 已经全支持、又本就在随包分发（7z 加密写入在用）。
//! 代价只有两条：解压要多起一次进程、解出的中间文件落地暂存目录（见 `stage`）。
//!
//! 只读——ISO 是光盘镜像，Plico 不提供打包成 ISO 的能力（有需要直接用 `7zz a -tiso`）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use plico_core::{
    ArchiveInfo, ArchiveReader, Entry, ExtractOptions, ExtractReport, Format, PlicoError, Progress,
    Result,
};

use crate::cli_list::{cli, parse_listing, run, to_entry};

pub struct IsoReader {
    path: PathBuf,
    info: ArchiveInfo,
    entries: Vec<Entry>,
}

impl IsoReader {
    pub fn open(path: &Path) -> Result<Self> {
        let listed = run(&["l", "-slt", &path.to_string_lossy()], None)?;
        if !listed.success {
            return Err(PlicoError::Corrupt(
                listed
                    .stderr
                    .lines()
                    .last()
                    .unwrap_or("7zz 列目录失败")
                    .to_string(),
            ));
        }

        let blocks = parse_listing(&listed.stdout);
        let mut entries: Vec<Entry> = blocks.iter().filter_map(to_entry).collect();
        // 7zz 对 ISO 偶尔把同一个目录重复列一遍（Joliet 表与主表都能走到同一路径），
        // 列表里出现两条同名同类型条目时只留第一条，否则界面上会出现「幽灵行」
        entries.dedup_by(|a, b| a.path == b.path && a.is_dir == b.is_dir);

        let mut info = ArchiveInfo::new(Format::Iso, &entries);
        info.fill_compressed_from_archive(std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
        Ok(Self {
            path: path.to_path_buf(),
            info,
            entries,
        })
    }

    pub fn extract(
        &self,
        options: &ExtractOptions,
        on_progress: &mut dyn FnMut(Progress),
        should_cancel: &dyn Fn() -> bool,
    ) -> Result<ExtractReport> {
        let files_total = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path))
            .count();
        let bytes_total: u64 = self
            .entries
            .iter()
            .filter(|e| !e.is_dir && options.accepts(&e.path))
            .map(|e| e.size)
            .sum();

        let stage = crate::stage::stage_dir(options, "iso");
        std::fs::create_dir_all(&stage)?;

        let mut report = ExtractReport::default();
        let cli = cli()?;
        let outcome = crate::stage::stage_extract(
            &cli,
            &self.path,
            &stage,
            options.only.as_ref(),
            options.password.as_deref(),
            bytes_total,
            on_progress,
            should_cancel,
        );

        if outcome.is_ok() && !should_cancel() {
            if let Err(err) = crate::stage::merge_stage(
                &stage,
                options,
                &mut report,
                on_progress,
                should_cancel,
                files_total,
                bytes_total,
            ) {
                let _ = std::fs::remove_dir_all(&stage);
                return Err(err);
            }
        }
        let _ = std::fs::remove_dir_all(&stage);
        outcome?;
        Ok(report)
    }

    /// ISO 是整盘镜像，没有「CRC 校验」的概念，用 `t` 实际读一遍全部扇区即可。
    pub fn verify(&self, _password: Option<&str>, should_cancel: &dyn Fn() -> bool) -> Result<u64> {
        let target = self.path.to_string_lossy().to_string();
        let out = run(&["t", &target], None)?;
        if should_cancel() {
            return Err(PlicoError::Cancelled);
        }
        if !out.success {
            return Err(PlicoError::Corrupt("7zz 校验失败：镜像损坏".to_string()));
        }
        Ok(self.info.total_size)
    }
}

impl ArchiveReader for IsoReader {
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
        let cli = cli()?;
        let max = limit.unwrap_or(8 * 1024 * 1024);

        let mut child = Command::new(&cli)
            .arg("e")
            .arg("-so")
            .arg("-bd")
            .arg(&self.path)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(PlicoError::Io)?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| PlicoError::Other("7zz 没有可读的输出".to_string()))?;
        let mut buffer = Vec::with_capacity(max.min(64 * 1024));
        let read = stdout
            .by_ref()
            .take(max as u64)
            .read_to_end(&mut buffer)
            .map_err(PlicoError::Io)?;
        // 读完就关管道，7zz 会因 EPIPE 提前退出，这正是我们要的
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
        if read == 0 && max > 0 {
            return Err(PlicoError::EntryNotFound(path.to_string()));
        }
        Ok(buffer)
    }
}