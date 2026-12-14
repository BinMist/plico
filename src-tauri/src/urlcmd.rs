//! Finder Sync 扩展发来的 `plico://` 请求。
//!
//! 扩展本身跑在沙箱里，不能解压也不能起进程，所以它只负责拼 URL；
//! 真正的活在这里做，和 GUI、CLI 共用同一套 Rust 引擎。
//!
//! - `plico://extract?src=<归档路径>&dest=<输出目录>`
//! - `plico://compress?src=<源路径或文件夹>&out=<输出 zip>`

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use plico_core::{ConflictPolicy, ExtractOptions};
use plico_formats::{create, CreateOptions, OutputFormat};
use tauri::{AppHandle, Emitter, Manager};

pub const EVENT: &str = "finder-action";

pub fn handle(app: &AppHandle, url: &url::Url) {
    let action = url.host_str().unwrap_or_default().to_string();
    let params: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let app = app.clone();

    std::thread::spawn(move || {
        let lang = crate::prefs::locale(&app);
        let zh = lang == "zh";
        let result = match action.as_str() {
            "extract" => extract(&params, zh),
            "compress" => compress(&params, zh),
            // 脚本/快捷指令直接开浏览窗口，不再过一道文件选择框
            "browse" => match required(&params, "src") {
                Ok(src) => {
                    let shown = src.to_string_lossy().to_string();
                    crate::open_browse_window(&app, Some(&shown)).and_then(|_| {
                        Ok(if zh {
                            format!("已打开 {shown}")
                        } else {
                            format!("Browsing {shown}")
                        })
                    })
                }
                Err(err) => Err(err),
            },
            // 脚本里 `open "plico://settings"` 直接开设置窗口
            "settings" => crate::open_settings(app.clone()).map(|_| {
                if zh {
                    "已打开设置".to_string()
                } else {
                    "Settings opened".to_string()
                }
            }),
            _ => Err(if zh {
                format!("不认识的动作：{action}")
            } else {
                format!("Unknown action: {action}")
            }),
        };

        match result {
            Ok(message) => notify(&app, message, false),
            Err(message) => notify(&app, message, true),
        }
    });
}

fn extract(params: &HashMap<String, String>, zh: bool) -> Result<String, String> {
    let src = required(params, "src")?;
    let dest = params
        .get("dest")
        .map(PathBuf::from)
        .unwrap_or_else(|| src.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")));

    std::fs::create_dir_all(&dest).map_err(|err| {
        if zh {
            format!("建不了输出目录：{err}")
        } else {
            format!("Cannot create output folder: {err}")
        }
    })?;

    let options = ExtractOptions {
        dest: dest.clone(),
        conflict: ConflictPolicy::Rename,
        preserve_mode: true,
        keep_xattrs: true,
        password: None,
        only: None,
        root_remap: None,
        on_conflict: None,
        skip_entries: None,
        on_entry_done: None,
    };
    let report = plico_formats::extract(&src, &options, &mut |_| {}, &|| false)
        .map_err(|err| {
            if zh {
                format!("解压失败：{err}")
            } else {
                format!("Extraction failed: {err}")
            }
        })?;
    Ok(if zh {
        format!("已解压 {} 个文件到 {}", report.files, dest.display())
    } else {
        format!("Extracted {} file(s) to {}", report.files, dest.display())
    })
}

fn compress(params: &HashMap<String, String>, zh: bool) -> Result<String, String> {
    let src = required(params, "src")?;
    let out = match params.get("out") {
        Some(path) => PathBuf::from(path),
        None => {
            let name = src
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| if zh { "归档".into() } else { "Archive".into() });
            src.parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!("{name}.zip"))
        }
    };

    let options = CreateOptions {
        format: OutputFormat::Zip,
        level: 6,
        preserve_mode: true,
        keep_xattrs: true,
        solid: false,
        header_encryption: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: None,
        split: None,
        exclude_mac: true,
        delete_source: false,
        threads: None,
        exclude: Vec::new(),
        each: false,
        verify: true,
    };
    create(&out, &[src.clone()], &options, &mut |_| {}, &|| false)
        .map_err(|err| {
            if zh {
                format!("压缩失败：{err}")
            } else {
                format!("Compression failed: {err}")
            }
        })?;
    Ok(if zh {
        format!("已创建 {}", out.display())
    } else {
        format!("Created {}", out.display())
    })
}

fn required(params: &HashMap<String, String>, key: &str) -> Result<PathBuf, String> {
    let raw = params
        .get(key)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("缺少参数 {key}"))?;
    let path = PathBuf::from(raw);
    if !path.exists() {
        return Err(format!("找不到 {}", path.display()));
    }
    Ok(path)
}

/// 结果给哪个窗口看：优先当前聚焦的，其次主窗口。
///
/// 多窗口时不能 app.emit 广播——那样每个窗口都会弹一遍提示条。
pub fn active_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    app.webview_windows()
        .into_values()
        .find(|window| window.is_focused().unwrap_or(false))
        .or_else(|| app.get_webview_window("main"))
}

fn notify(app: &AppHandle, message: String, failed: bool) {
    // 窗口可能在最小化或已关，先把用户叫回来再看提示条
    let Some(window) = active_window(app) else {
        return;
    };
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    let _ = window.emit(EVENT, (message, failed));
}