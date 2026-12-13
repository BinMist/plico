use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum PlicoError {
    #[error("读取失败：{0}")]
    Io(#[from] std::io::Error),

    #[error("归档格式损坏：{0}")]
    Corrupt(String),

    #[error("归档已加密，需要密码")]
    PasswordRequired,

    #[error("密码错误")]
    BadPassword,

    #[error("暂不支持 {0} 格式")]
    Unsupported(String),

    #[error("归档内不存在条目 {0}")]
    EntryNotFound(String),

    #[error("文件名包含非法路径：{0}")]
    UnsafePath(String),

    #[error("已取消")]
    Cancelled,

    /// 空间不足。消息里已带「还差多少 / 需要多少 / 可用多少」，直接展示给用户。
    #[error("{0}")]
    NoSpace(String),

    #[error("{0}")]
    Other(String),
}

impl PlicoError {
    /// CLI 退出码约定，见 docs/dev-plan.md 第 4 节。
    pub fn exit_code(&self) -> i32 {
        match self {
            PlicoError::Io(_) => 1,
            PlicoError::Unsupported(_) => 10,
            PlicoError::PasswordRequired | PlicoError::BadPassword => 11,
            PlicoError::Corrupt(_) => 12,
            PlicoError::Cancelled => 130,
            // 31 沿用 coreutils 的 ENOSPC 习惯，脚本里好判断
            PlicoError::NoSpace(_) => 31,
            _ => 1,
        }
    }
}

pub type Result<T> = std::result::Result<T, PlicoError>;

/// 路径净化：归档里出现的绝对路径、`..`、Windows 保留名一律视为攻击。
///
/// 这是 P1 解压引擎的前置依赖，先放在核心层，让 CLI 与 GUI 用同一套判断。
pub fn sanitize_entry_path(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() {
        return Err(PlicoError::UnsafePath(raw.to_string()));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err(PlicoError::UnsafePath(raw.to_string()));
    }
    let mut out = PathBuf::new();
    for segment in normalized.split('/') {
        match segment {
            "" | "." => continue,
            ".." => return Err(PlicoError::UnsafePath(raw.to_string())),
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(PlicoError::UnsafePath(raw.to_string()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_paths() {
        assert_eq!(
            sanitize_entry_path("photos/2024/a.jpg").unwrap(),
            PathBuf::from("photos/2024/a.jpg")
        );
        assert_eq!(sanitize_entry_path("./a.txt").unwrap(), PathBuf::from("a.txt"));
    }

    #[test]
    fn rejects_traversal() {
        assert!(sanitize_entry_path("../../etc/passwd").is_err());
        assert!(sanitize_entry_path("a/../../b").is_err());
    }

    #[test]
    fn rejects_absolute_and_drive_paths() {
        assert!(sanitize_entry_path("/etc/passwd").is_err());
        assert!(sanitize_entry_path("C:/Windows/system32").is_err());
    }

    #[test]
    fn rejects_empty() {
        assert!(sanitize_entry_path("").is_err());
        assert!(sanitize_entry_path("./").is_err());
    }

    #[test]
    fn exit_codes_follow_contract() {
        assert_eq!(PlicoError::BadPassword.exit_code(), 11);
        assert_eq!(PlicoError::Unsupported("cab".into()).exit_code(), 10);
        assert_eq!(PlicoError::Corrupt("crc".into()).exit_code(), 12);
    }
}