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
    // 单选用 `src`；多选时扩展会补 `src2`、`src3`…（URL 里同名参数会被收成一个，
    // 所以按下标排开，名字顺序也就是 Finder 里的选中顺序）
    let mut sources = Vec::new();
    let mut index = 1usize;
    loop {
        let key = if index == 1 { "src".to_string() } else { format!("src{index}") };
        match params.get(&key).filter(|value| !value.is_empty()) {
            Some(path) => {
                let path = PathBuf::from(path);
                if !path.exists() {
                    return Err(if zh {
                        format!("找不到 {}", path.display())
                    } else {
                        format!("Not found: {}", path.display())
                    });
                }
                sources.push(path);
                index += 1;
            }
            // 缺少某一位就停：src2 之后断了不该继续找 src3
            None => break,
        }
    }
    if sources.is_empty() {
        return Err("缺少参数 src".to_string());
    }

    // 格式：zip 默认，7z / tgz 由右键子菜单指定
    let (format, suffix) = match params.get("format").map(|value| value.as_str()) {
        Some("7z") => (OutputFormat::SevenZ, "7z"),
        Some("tgz") | Some("tar.gz") | Some("targz") => (OutputFormat::TarGz, "tar.gz"),
        _ => (OutputFormat::Zip, "zip"),
    };

    let first = &sources[0];
    let out = match params.get("out") {
        Some(path) => PathBuf::from(path),
        None => {
            let stem = if sources.len() > 1 {
                first
                    .parent()
                    .and_then(|parent| parent.file_name())
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| if zh { "归档".into() } else { "Archive".into() })
            } else {
                let is_dir = first.is_dir();
                let raw = first
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| if zh { "归档".into() } else { "Archive".into() });
                if is_dir {
                    raw
                } else {
                    Path::new(&raw)
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                        .unwrap_or(raw)
                }
            };
            first
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!("{stem}.{suffix}"))
        }
    };

    let options = CreateOptions {
        format,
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
    create(&out, &sources, &options, &mut |_| {}, &|| false).map_err(|err| {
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
    let Some(window) = active_window(app) else {
        return;
    };
    // 成功时不再把窗口拽到前台：右键压缩完，产物就落在 Finder 当前目录里，
    // 用户眼睛还在 Finder 上。窗口本来就开着才顺手弹一条提示条。
    // 失败必须叫回来——否则用户只看到「什么都没发生」。
    let visible = window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false);
    if !failed && !visible {
        return;
    }
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    let _ = window.emit(EVENT, (message, failed));
}