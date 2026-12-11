use crate::detect::Format;
use crate::entry::Entry;
use crate::error::Result;

/// 打开归档后能立刻知道的信息，不需要解压任何条目。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveInfo {
    pub format: String,
    pub entry_count: usize,
    pub total_size: u64,
    pub total_compressed: u64,
    pub encrypted: bool,
    /// 7z 的加密头（`-mhe=on`）：不先解锁连文件名都看不到，
    /// 这时条目表要等密码输入后才能读出来。
    #[serde(default)]
    pub header_encrypted: bool,
}

impl ArchiveInfo {
    pub fn new(format: Format, entries: &[Entry]) -> Self {
        Self {
            format: format.as_str().to_string(),
            entry_count: entries.len(),
            total_size: entries.iter().filter(|e| !e.is_dir).map(|e| e.size).sum(),
            total_compressed: entries.iter().map(|e| e.compressed).sum(),
            encrypted: entries.iter().any(|e| e.encrypted),
            header_encrypted: false,
        }
    }

    /// tar、7z 这类格式不在头部逐条记录压缩后体积，这时用归档文件本身的
    /// 大小兜底，比报 0（进而显示成 1.00x 压缩比）更接近事实。
    pub fn fill_compressed_from_archive(&mut self, archive_bytes: u64) {
        if self.total_compressed == 0 {
            self.total_compressed = archive_bytes;
        }
    }

    /// 压缩比，1 表示没有压缩效果。CLI 与状态栏共用同一算法，避免两处数字对不上。
    pub fn ratio(&self) -> f64 {
        if self.total_compressed == 0 || self.total_size == 0 {
            return 1.0;
        }
        self.total_size as f64 / self.total_compressed as f64
    }
}

/// 归档读取接口。
///
/// P0 只要求一次性拿到条目列表；P1 会在这里加流式读取与分页，
/// 但 `entries()` 的语义保持不变，GUI 列表可以先行开发。
pub trait ArchiveReader {
    fn info(&self) -> &ArchiveInfo;
    fn entries(&self) -> &[Entry];
    /// 读取单个条目内容，`limit` 用于预览请求的大小上限。
    ///
    /// `password` 只对加密归档有意义（目前是 AES zip），其它格式忽略。
    fn read_entry(
        &self,
        path: &str,
        limit: Option<usize>,
        password: Option<&str>,
    ) -> Result<Vec<u8>>;
}