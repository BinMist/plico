//! 磁盘空间预检。
//!
//! 目的不是精确预测产物大小（压缩率事先算不出来），而是把「写到一半 ENOSPC」
//! 变成「动手前就告诉用户还差多少」。所以估算一律偏保守：源大小 × 1.05，
//! 再加一点固定余量。

use std::path::{Path, PathBuf};

use crate::{PlicoError, Result};

/// 预留的固定余量：文件系统元数据、分卷头、临时索引都从这里出。
pub const SLACK: u64 = 64 * 1024 * 1024;

/// 把字节数说成人话（`1.2 GB`）。与 CLI / GUI 的显示口径一致。
pub fn human_size(bytes: u64) -> String {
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

/// 路径所在卷的可用字节。路径不存在时往上找到第一个存在的祖先。
///
/// 返回 `None` 表示问不出来（非 unix、路径整条都不存在），这时**不做**预检——
/// 宁可不报，也不要因为探测失败挡住正常操作。
#[cfg(unix)]
pub fn available_space(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let probe: PathBuf = nearest_existing(path)?;
    let c_path = CString::new(probe.as_os_str().as_bytes()).ok()?;
    // SAFETY: 只读调用 statvfs，指针来自有效的 CString，失败时返回非 0
    let stat = unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c_path.as_ptr(), &mut stat) != 0 {
            return None;
        }
        stat
    };
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

#[cfg(not(unix))]
pub fn available_space(_path: &Path) -> Option<u64> {
    None
}

fn nearest_existing(path: &Path) -> Option<PathBuf> {
    let mut probe = if path.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        path.to_path_buf()
    };
    loop {
        if probe.exists() {
            return Some(probe);
        }
        if !probe.pop() {
            return None;
        }
        if probe.as_os_str().is_empty() {
            return Some(PathBuf::from("/"));
        }
    }
}

/// 写之前先问一句「装得下吗」。装不下就报还差多少，而不是让写盘失败。
pub fn ensure_space(dir: &Path, needed: u64) -> Result<()> {
    let Some(free) = available_space(dir) else {
        return Ok(());
    };
    if needed <= free {
        return Ok(());
    }
    Err(PlicoError::NoSpace(format!(
        "空间不足：还差 {}（需要 {}，{} 只有 {} 可用）",
        human_size(needed - free),
        human_size(needed),
        dir.display(),
        human_size(free)
    )))
}

/// 打包一条源大约要占多少：源大小 × 1.05 + 固定余量。
///
/// 压缩本来只会变小，多算 5% 是为了分卷表、恢复记录、tar 的 512 字节对齐
/// 这些看不见的开销；实在低估了，写盘那一步仍会报错，但至少不会差一个数量级。
pub fn create_estimate(source_bytes: u64) -> u64 {
    source_bytes
        .saturating_add(source_bytes / 20)
        .saturating_add(SLACK)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_human_sizes() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(999), "999 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }

    #[test]
    fn estimate_has_slack() {
        assert_eq!(create_estimate(0), SLACK);
        assert!(create_estimate(100 * 1024 * 1024) > 100 * 1024 * 1024);
    }

    #[test]
    fn knows_the_volume_of_a_missing_path() {
        // 家里不存在的深层路径也应该能问出所在卷的可用空间
        let probe = std::env::temp_dir().join("plico-definitely-missing/deeper/still");
        if cfg!(unix) {
            assert!(available_space(&probe).is_some());
        }
    }

    #[test]
    fn rejects_impossible_requests() {
        // 10 EB 无论如何装不下，必须报「空间不足」而不是放行
        if cfg!(unix) {
            let err = ensure_space(&std::env::temp_dir(), u64::MAX / 2).unwrap_err();
            assert!(format!("{err}").contains("空间不足"), "{err}");
        }
    }
}