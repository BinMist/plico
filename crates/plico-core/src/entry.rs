use serde::{Deserialize, Serialize};

/// 归档中的一个条目。
///
/// 字段名对外统一 camelCase：Tauri 命令直接序列化给前端，
/// CLI 的 `--json` 也用同一套结构，避免两处各写一份。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    /// 归档内相对路径，统一用 `/` 分隔。
    pub path: String,
    /// 原始大小（字节）。
    pub size: u64,
    /// 压缩后大小（字节）。无压缩语义的格式填 0。
    pub compressed: u64,
    /// Unix 时间戳（秒），未知为 None。
    pub mtime: Option<i64>,
    /// Unix 权限位，未知为 None。
    pub mode: Option<u32>,
    pub is_dir: bool,
    pub encrypted: bool,
}

impl Entry {
    pub fn file(path: impl Into<String>, size: u64) -> Self {
        Self {
            path: path.into(),
            size,
            compressed: 0,
            mtime: None,
            mode: None,
            is_dir: false,
            encrypted: false,
        }
    }

    pub fn dir(path: impl Into<String>) -> Self {
        Self {
            is_dir: true,
            ..Self::file(path, 0)
        }
    }

    /// 只保留最后一段，供列表主列显示；完整路径在 tooltip 与状态栏用。
    pub fn basename(&self) -> &str {
        match self.path.rfind('/') {
            Some(idx) => &self.path[idx + 1..],
            None => &self.path,
        }
    }
}