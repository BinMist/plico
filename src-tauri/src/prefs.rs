//! 用户偏好：一份 JSON，落在 app data 目录（`~/Library/Application Support/app.plico.desktop/prefs.json`）。
//!
//! 只存“下次启动还该生效”的东西；窗口尺寸、当前筛选这类会话态不进这里。
//! 字段全部带默认值：文件缺字段、写坏了、甚至不存在，都退回默认盘，不让设置项把启动拖死。

use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Prefs {
    /// `system` / `zh` / `en`
    pub locale: String,
    /// `rename` / `skip` / `overwrite` / `ask`
    pub conflict: String,
    /// 压缩面板的默认格式
    pub default_format: String,
    /// 压缩时默认跳过 .DS_Store / ._*
    pub exclude_mac: bool,
    /// 压缩时把 Finder 标签、资源叉等扩展属性一起打进包（zip / tar 有效）
    pub keep_xattrs: bool,
    /// 一次拖进多个项目时各自成包（Keka 的默认行为）；关着就合成一个包
    pub each_source: bool,
    /// 压缩完默认回读校验
    pub verify: bool,
    /// 解压完成后在访达里定位目标目录
    pub reveal_after_extract: bool,
    /// 启动时自动检查更新
    pub auto_check_update: bool,
    /// 拖拽临时目录保留天数，0 表示不清理
    pub temp_keep_days: u32,
    /// 列表里是否显示条目所在的路径
    pub show_path_hint: bool,
    /// 解压时是否先建一个与归档同名的文件夹（Keka 默认这么做）
    pub extract_into_folder: bool,
    /// 压缩档位 0–4：存储 / 快 / 正常 / 慢 / 极限（真正传给引擎的是 0/1/3/5/7/9）
    pub level: u32,
    /// 7z 固实压缩（`-ms=on`）。默认关：关着走内置 writer，开着走 7-Zip 组件
    pub solid: bool,
    /// 7z 连文件名一起加密（`-mhe=on`），只在设了密码时有效
    pub encrypt_header: bool,
    /// 符号链接：`skip` 不写入 / `store` 保留链接（仅 7z）/ `follow` 跟随目标
    pub symlinks: String,
    /// 分卷大小（MB），0 表示不分卷
    pub split_mb: u32,
    /// 同时进行的任务数上限（1–4）。超出的任务在界面里排队等前面跑完
    pub concurrency: u32,
    /// 压缩线程数上限，0 表示交给引擎自己决定（7z 会吃满核数）
    pub threads: u32,
    /// 压缩时排除的规则：`*` 任意多字符、`?` 单字符；写成目录名会按路径段匹配
    pub exclude_patterns: Vec<String>,
    /// 是否把压缩密码记在钥匙串里（明文不再写本文件）
    pub remember_password: bool,
    /// 首启引导卡是否已经看过（看过就不再出现）
    #[serde(default)]
    pub onboarded: bool,
    /// 旧版本留下的明文字段：只在读盘时用来迁移到钥匙串，写盘时不再输出
    #[serde(rename = "password", skip_serializing)]
    pub legacy_password: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            locale: "system".to_string(),
            conflict: "rename".to_string(),
            default_format: "zip".to_string(),
            exclude_mac: true,
            keep_xattrs: true,
            each_source: false,
            verify: false,
            reveal_after_extract: false,
            auto_check_update: true,
            temp_keep_days: 1,
            show_path_hint: true,
            extract_into_folder: true,
            level: 2,
            solid: false,
            encrypt_header: false,
            symlinks: "skip".to_string(),
            split_mb: 0,
            concurrency: 2,
            threads: 0,
            exclude_patterns: Vec::new(),
            remember_password: false,
            onboarded: false,
            legacy_password: String::new(),
        }
    }
}

impl Prefs {
    /// 把越界的取值收回来：设置文件是可以手改的，别让一个错值把行为带跑。
    fn sanitize(mut self) -> Self {
        if !matches!(self.locale.as_str(), "system" | "zh" | "en") {
            self.locale = "system".to_string();
        }
        if !matches!(
            self.conflict.as_str(),
            "rename" | "skip" | "overwrite" | "ask"
        ) {
            self.conflict = "rename".to_string();
        }
        if !matches!(
            self.default_format.as_str(),
            // rar 也收：系统里没装 `rar` 时前端不会摆出这一项，但用户可能
            // 先装着 rar 设成默认、之后又卸了——这是用户的选择，不该悄悄改回 zip
            "zip" | "7z" | "rar" | "tar" | "tar.gz" | "tar.bz2" | "tar.xz" | "tar.zst"
                | "lzma" | "lz" | "br" | "lz4"
        ) {
            self.default_format = "zip".to_string();
        }
        // 线程数留个上限：大于物理核数的意义不大，写坏了也别让它变成 0 以外的怪数
        self.threads = self.threads.min(64);
        // 排除规则顺手清干净：空串、只填空格的条目直接丢掉
        self.exclude_patterns = self
            .exclude_patterns
            .into_iter()
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
        // 上限 365 天，防止手写成天文数字把清理逻辑绕过去
        self.temp_keep_days = self.temp_keep_days.min(365);
        // 0–4 是「存储/快/正常/慢/极限」五档；旧版本存的是 0–9，按最近档位折回
        if self.level > 4 {
            self.level = match self.level {
                9 => 4,
                7 | 8 => 3,
                3..=6 => 2,
                2 => 1,
                _ => 0,
            };
        }
        if !matches!(self.symlinks.as_str(), "skip" | "store" | "follow") {
            self.symlinks = "skip".to_string();
        }
        // 分卷上限 10 GB，再大就不是"分卷"了
        self.split_mb = self.split_mb.min(10 * 1024);
        // 并发 1–4：0 或手写的怪值都收回 1，别让界面出现"永远不开始"的队列
        self.concurrency = self.concurrency.clamp(1, 4);
        self
    }
}

/// 当前生效的语言，只留 `zh` / `en` 两种。
///
/// Rust 侧要发提示（Finder 服务干完活、`plico://` 解压完成）时也用它，
/// 所以放一个进程级缓存，`prefs_set` 时同步刷新。
static LOCALE: RwLock<Option<String>> = RwLock::new(None);

fn path_of(app: &AppHandle) -> Option<std::path::PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("prefs.json"))
}

pub fn load(app: &AppHandle) -> Prefs {
    let Some(path) = path_of(app) else {
        return Prefs::default();
    };
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Prefs::default();
    };
    let mut prefs = serde_json::from_str::<Prefs>(&text).unwrap_or_default().sanitize();
    // 老版本把密码明文存在这里：读到就搬进钥匙串，再把明文从文件里抹掉
    if !prefs.legacy_password.trim().is_empty() {
        if crate::keychain::save(prefs.legacy_password.trim()).is_ok() {
            prefs.remember_password = true;
        }
        prefs.legacy_password.clear();
        let _ = save(app, &prefs);
    }
    prefs
}

pub fn save(app: &AppHandle, prefs: &Prefs) -> Result<Prefs, String> {
    let prefs = prefs.clone().sanitize();
    let path = path_of(app).ok_or_else(|| "找不到偏好设置目录".to_string())?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(&prefs).map_err(|err| err.to_string())?;
    std::fs::write(&path, text).map_err(|err| err.to_string())?;
    set_locale(resolve(&prefs.locale).to_string());
    Ok(prefs)
}

/// `system` 按 macOS 的 `AppleLocale` 判定，认不出的一律落到英文。
fn system_locale() -> String {
    let raw = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    if raw.starts_with("zh") {
        "zh".to_string()
    } else if raw.is_empty() {
        // defaults 读不到时看环境变量，再不行按中文（项目主要用户是中文）
        let lang = std::env::var("LANG").unwrap_or_default();
        if lang.starts_with("en") {
            "en".to_string()
        } else {
            "zh".to_string()
        }
    } else {
        "en".to_string()
    }
}

pub fn resolve(locale: &str) -> &'static str {
    match locale {
        "zh" => "zh",
        "en" => "en",
        _ => {
            if system_locale() == "zh" {
                "zh"
            } else {
                "en"
            }
        }
    }
}

pub fn set_locale(value: String) {
    if let Ok(mut slot) = LOCALE.write() {
        *slot = Some(value);
    }
}

/// 默认压缩格式（`zip` / `7z` / `tar.gz` …）。Finder 服务要用它。
pub fn default_format(app: &AppHandle) -> String {
    load(app).default_format
}

/// 取当前语言；还没初始化时按偏好文件现算一次。
pub fn locale(app: &AppHandle) -> String {
    if let Ok(slot) = LOCALE.read() {
        if let Some(value) = slot.as_ref() {
            return value.clone();
        }
    }
    let value = resolve(&load(app).locale).to_string();
    set_locale(value.clone());
    value
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let prefs = Prefs::default();
        assert_eq!(prefs.locale, "system");
        assert_eq!(prefs.conflict, "rename");
        assert_eq!(prefs.temp_keep_days, 1);
        assert_eq!(prefs.level, 2);
        assert_eq!(prefs.split_mb, 0);
    }

    /// 老文件里的明文密码只用来迁移，写盘时不能再出现
    #[test]
    fn legacy_password_is_never_written_back() {
        let loaded: Prefs =
            serde_json::from_str(r#"{"level":2,"password":"hunter2"}"#).unwrap();
        assert_eq!(loaded.legacy_password, "hunter2");

        let mut prefs = Prefs::default();
        prefs.legacy_password = "hunter2".to_string();
        let text = serde_json::to_string(&prefs).unwrap();
        assert!(!text.contains("password"), "明文密码不该再写进文件：{text}");
        assert!(!text.contains("hunter2"));
    }

    #[test]
    fn bad_values_fall_back() {
        let prefs = Prefs {
            locale: "fr".to_string(),
            conflict: "merge".to_string(),
            default_format: "lha".to_string(),
            temp_keep_days: 99_999,
            level: 42,
            split_mb: 999_999,
            ..Prefs::default()
        }
        .sanitize();
        assert_eq!(prefs.locale, "system");
        assert_eq!(prefs.conflict, "rename");
        assert_eq!(prefs.default_format, "zip");
        assert_eq!(prefs.temp_keep_days, 365);
        // 越界的档位收回第一档（旧版 0–9 语义已换成 0–4 五档）
        assert_eq!(prefs.level, 0);
        assert_eq!(prefs.split_mb, 10 * 1024);
    }

    #[test]
    fn legacy_level_maps_to_nearest_preset() {
        // ≤4 直接当新档位；>4 是旧版 0–9 语义，折到最近一档
        let cases = [(0, 0), (2, 2), (4, 4), (5, 2), (6, 2), (7, 3), (8, 3), (9, 4)];
        for (raw, expected) in cases {
            let prefs = Prefs {
                level: raw,
                ..Prefs::default()
            }
            .sanitize();
            assert_eq!(prefs.level, expected, "旧档位 {raw} 应折成 {expected}");
        }
    }

    /// 老版本写下的 prefs.json 少了新字段也必须能读，缺的走默认值。
    #[test]
    fn missing_fields_use_defaults() {
        let prefs: Prefs = serde_json::from_str(r#"{"locale":"en"}"#).unwrap();
        assert_eq!(prefs.locale, "en");
        assert_eq!(prefs.conflict, "rename");
        assert!(prefs.exclude_mac);
    }
}