//! 解压后的元数据回写。
//!
//! 归档里的时间戳和权限位算内容的一部分：丢了时间，相册和备份按日期排序就乱；
//! 丢了执行位，`./install.sh` 直接 permission denied。所以每个读取器写完一个
//! 条目都要调这里。
//!
//! 失败一律忽略：元数据写不上去（比如目标在只读卷上）不该让整次解压判负。

use std::path::{Path, PathBuf};

/// 把一个条目的权限位与修改时间套到磁盘上的 `path`。
pub fn apply(path: &Path, mode: Option<u32>, mtime: Option<i64>) {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777));
    }
    #[cfg(not(unix))]
    let _ = mode;

    if let Some(secs) = mtime {
        set_mtime(path, secs);
    }
}

/// 只改修改时间，不动访问时间。
#[cfg(unix)]
fn set_mtime(path: &Path, secs: i64) {
    use std::os::unix::ffi::OsStrExt;

    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let stamp = libc::timespec {
        tv_sec: secs as libc::time_t,
        tv_nsec: 0,
    };
    let times = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        stamp,
    ];
    // SAFETY: c_path 是有效的 C 字符串，times 指向两块合法的 timespec
    unsafe {
        libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0);
    }
}

#[cfg(not(unix))]
fn set_mtime(_path: &Path, _secs: i64) {}

/// 目录的时间戳得攒着最后套。
///
/// 目录的 mtime 由「往里写东西」这个动作本身刷新，所以边解边设等于白设——
/// 必须等整棵子树写完，再从最深的目录往上倒着回填。
#[derive(Default)]
pub struct DirStamps {
    items: Vec<(PathBuf, Option<u32>, Option<i64>)>,
}

impl DirStamps {
    pub fn add(&mut self, path: PathBuf, mode: Option<u32>, mtime: Option<i64>) {
        if mode.is_some() || mtime.is_some() {
            self.items.push((path, mode, mtime));
        }
    }

    /// 倒序套用（后被加入的是更浅的父目录）。
    pub fn finish(self) {
        for (path, mode, mtime) in self.items.into_iter().rev() {
            apply(&path, mode, mtime);
        }
    }
}