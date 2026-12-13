//! 压缩密码存 macOS 钥匙串，不再明文写 `prefs.json`。
//!
//! 走系统的 `security` 命令行而不是引 `security-framework`：这里只有「存一个、
//! 读一个、删一个」三件事，多一个 FFI 依赖不值当，出问题也方便在终端里复现。
//! 服务名固定成 bundle id，账号固定 `compress-password` —— 一条记录只放一份密码。

use std::process::Command;

const SERVICE: &str = "app.plico.desktop";
const ACCOUNT: &str = "compress-password";

/// 读取已保存的密码；没存过（或钥匙串被清空）返回 `None`。
pub fn read() -> Option<String> {
    let output = Command::new("security")
        .args(["find-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').to_string();
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

/// 写入或更新密码（`-U` 表示已存在就覆盖，不会报「已存在」）。
pub fn save(value: &str) -> Result<(), String> {
    let status = Command::new("security")
        .args(["add-generic-password", "-U", "-s", SERVICE, "-a", ACCOUNT, "-w", value])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|err| format!("调用 security 失败：{err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("钥匙串写入失败".to_string())
    }
}

/// 删除记录；本来就没有也算成功。
pub fn clear() -> Result<(), String> {
    let status = Command::new("security")
        .args(["delete-generic-password", "-s", SERVICE, "-a", ACCOUNT])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|err| format!("调用 security 失败：{err}"))?;
    // 找不到记录时 security 退出码 44，当作已清空
    if status.success() || status.code() == Some(44) {
        Ok(())
    } else {
        Err("钥匙串删除失败".to_string())
    }
}

/// 当前是否有保存的密码（设置面板用来显示「已保存」状态）。
pub fn has_password() -> bool {
    read().is_some()
}