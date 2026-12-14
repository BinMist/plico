//! 压缩预设：把「格式 + 档位 + 固实 + 分卷 + 元数据/校验/链接」这一整套参数存成一条。
//!
//! 单独落一个 `presets.json`，不塞进 prefs：预设可能有几十条，而且删一条不该
//! 牵动偏好文件。文件坏了就当没有，不拦启动。

use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Preset {
    /// 空字符串表示新建，保存时由后端补一个
    pub id: String,
    pub name: String,
    pub format: String,
    /// 0–4：存储 / 快 / 正常 / 慢 / 极限
    pub level: u32,
    pub solid: bool,
    pub split_mb: u32,
    pub encrypt_header: bool,
    pub exclude_mac: bool,
    /// 把 Finder 标签 / 扩展属性一起打进包（zip、tar 有位置，7z、RAR 没有）。
    /// 老文件里没有这条，缺省按「保留」算，和全局偏好默认值一致。
    #[serde(default = "keep_true")]
    pub keep_xattrs: bool,
    pub verify: bool,
    pub symlinks: String,
}

impl Preset {
    /// 手改过的文件也要能挡住：格式、档位、链接策略都收回合法区间
    fn sanitize(mut self) -> Self {
        if !matches!(
            self.format.as_str(),
            "zip" | "7z" | "rar" | "tar" | "tar.gz" | "tar.bz2" | "tar.xz" | "tar.zst"
                | "lzma" | "lz" | "br" | "lz4"
        ) {
            self.format = "zip".to_string();
        }
        self.level = self.level.min(4);
        self.split_mb = self.split_mb.min(10 * 1024);
        if !matches!(self.symlinks.as_str(), "skip" | "store" | "follow") {
            self.symlinks = "skip".to_string();
        }
        self.name = self.name.trim().to_string();
        self
    }

    /// 供前端判重：两条预设除了 id / 名字以外完全一样就没必要存第二次
    pub fn same_as(&self, other: &Preset) -> bool {
        self.format == other.format
            && self.level == other.level
            && self.solid == other.solid
            && self.split_mb == other.split_mb
            && self.encrypt_header == other.encrypt_header
            && self.exclude_mac == other.exclude_mac
            && self.keep_xattrs == other.keep_xattrs
            && self.verify == other.verify
            && self.symlinks == other.symlinks
    }
}

fn keep_true() -> bool {
    true
}

/// 预设列表的进程内缓存：列表页读得很频繁，每次去解析文件没必要。
static CACHE: RwLock<Option<Vec<Preset>>> = RwLock::new(None);

fn path_of(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("presets.json"))
}

pub fn load(app: &AppHandle) -> Vec<Preset> {
    if let Ok(guard) = CACHE.read() {
        if let Some(list) = guard.as_ref() {
            return list.clone();
        }
    }
    let list = read_from_disk(app);
    if let Ok(mut guard) = CACHE.write() {
        *guard = Some(list.clone());
    }
    list
}

fn read_from_disk(app: &AppHandle) -> Vec<Preset> {
    let Some(path) = path_of(app) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Vec<Preset>>(&text)
        .unwrap_or_default()
        .into_iter()
        .map(Preset::sanitize)
        .filter(|p| !p.name.is_empty())
        .collect()
}

fn write(app: &AppHandle, list: &[Preset]) -> Result<(), String> {
    let path = path_of(app).ok_or_else(|| "找不到预设目录".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(list).map_err(|err| err.to_string())?;
    std::fs::write(&path, text).map_err(|err| err.to_string())?;
    if let Ok(mut guard) = CACHE.write() {
        *guard = Some(list.to_vec());
    }
    Ok(())
}

/// 新建或覆盖一条预设，返回落盘后的完整列表（顺序按写入先后）。
pub fn save(app: &AppHandle, mut preset: Preset) -> Result<Vec<Preset>, String> {
    let mut preset = preset.sanitize();
    if preset.name.is_empty() {
        return Err("预设名不能为空".to_string());
    }
    let mut list = read_from_disk(app);
    if preset.id.is_empty() {
        // 用时间戳当 id：不需要 UUID 依赖，同名预设也不会互相覆盖
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        preset.id = format!("p{stamp}");
        list.push(preset);
    } else if let Some(slot) = list.iter_mut().find(|p| p.id == preset.id) {
        *slot = preset;
    } else {
        list.push(preset);
    }
    write(app, &list)?;
    Ok(list)
}

pub fn delete(app: &AppHandle, id: &str) -> Result<Vec<Preset>, String> {
    let mut list = read_from_disk(app);
    list.retain(|p| p.id != id);
    write(app, &list)?;
    Ok(list)
}
#[cfg(test)]
mod tests {
    use super::Preset;

    /// 老 `presets.json`（P28 之前写的）里没有 `keepXattrs`，读进来必须是「保留」，
    /// 不能因为缺字段就静默变成「不保留」——那会让用户以为开关失灵。
    #[test]
    fn legacy_preset_without_keep_xattrs_defaults_to_true() {
        let legacy = r#"{
            "id": "p1",
            "name": "Old",
            "format": "zip",
            "level": 2,
            "solid": false,
            "splitMb": 0,
            "encryptHeader": false,
            "excludeMac": true,
            "verify": false,
            "symlinks": "skip"
        }"#;
        let preset: Preset = serde_json::from_str(legacy).unwrap();
        assert!(preset.keep_xattrs);
    }

    #[test]
    fn keep_xattrs_participates_in_dedup() {
        let base = Preset {
            id: "a".into(),
            name: "a".into(),
            format: "zip".into(),
            keep_xattrs: true,
            ..Preset::default()
        };
        let other = Preset {
            keep_xattrs: false,
            ..base.clone()
        };
        assert!(!base.same_as(&other));
    }
}
