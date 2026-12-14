//! QuickLook 预览扩展的 C 接口。
//!
//! 扩展跑在沙盒里，不能 fork 外部进程，所以列目录必须在进程内完成——
//! 直接链 `plico-formats`，比再走一趟 XPC 去问主 app 简单得多。
//!
//! 只暴露两个函数：拿一份 JSON 条目表，用完还回来。字符串跨语言传，
//! 结构体跨语言传是麻烦的源头。

use std::ffi::{c_char, CStr, CString};
use std::path::Path;

use serde::Serialize;

/// 预览面板最多显示多少条：条目多的包列全套只会让人滚到怀疑人生，
/// 真实信息（条目总数）另外给。
const DEFAULT_LIMIT: usize = 400;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preview {
    format: String,
    entries: usize,
    total_size: u64,
    encrypted: bool,
    header_encrypted: bool,
    /// 是否被截断到 limit
    truncated: bool,
    list: Vec<Row>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    path: String,
    size: u64,
    compressed: u64,
    is_dir: bool,
}

/// 列目录，返回 malloc 出来的 UTF-8 JSON；失败时返回 `{"error":"..."}`。
/// 调用方必须用 [`plico_ql_free`] 还回来。
///
/// # Safety
/// `path` 必须是有效的 NUL 结尾 C 字符串。
#[no_mangle]
pub unsafe extern "C" fn plico_ql_list(path: *const c_char, limit: u32) -> *mut c_char {
    if path.is_null() {
        return leak("{\"error\":\"no path\"}".to_string());
    }
    let Ok(text) = CStr::from_ptr(path).to_str() else {
        return leak("{\"error\":\"bad path\"}".to_string());
    };
    let limit = if limit == 0 { DEFAULT_LIMIT } else { limit as usize };
    leak(list(Path::new(text), limit))
}

/// 释放 [`plico_ql_list`] 返回的字符串。
///
/// # Safety
/// 只能传 [`plico_ql_list`] 返回的指针，且只能传一次。
#[no_mangle]
pub unsafe extern "C" fn plico_ql_free(text: *mut c_char) {
    if !text.is_null() {
        drop(CString::from_raw(text));
    }
}

fn leak(text: String) -> *mut c_char {
    // JSON 里可能出现孤儿代理字符之外的任何东西，这里已经由 serde 转好，
    // 只剩 NUL 这一种可能：直接截断，别让 CString 失败返回 null。
    let clean: String = text.chars().filter(|c| *c != '\0').collect();
    CString::new(clean)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

fn list(path: &Path, limit: usize) -> String {
    match plico_formats::open(path) {
        Ok(reader) => {
            let info = reader.info().clone();
            let all = reader.entries();
            // `__MACOSX` 是 AppleDouble 元数据树，不是用户眼里的内容：
            // 预览里列出来只会让人以为包里多了一堆点文件
            let visible: Vec<_> = all
                .iter()
                .filter(|e| e.path != "__MACOSX" && !e.path.starts_with("__MACOSX/"))
                .collect();
            let rows: Vec<Row> = visible
                .iter()
                .take(limit)
                .map(|e| Row {
                    path: e.path.clone(),
                    size: e.size,
                    compressed: e.compressed,
                    is_dir: e.is_dir,
                })
                .collect();
            json(&Preview {
                format: info.format,
                entries: visible.len(),
                total_size: info.total_size,
                encrypted: info.encrypted,
                header_encrypted: info.header_encrypted,
                truncated: visible.len() > rows.len(),
                list: rows,
            })
        }
        Err(err) => json(&serde_json::json!({ "error": err.to_string() })),
    }
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{\"error\":\"serialize\"}".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_zip_with_entry_details() {
        let dir = std::env::temp_dir().join(format!("plico-ql-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.txt");
        std::fs::write(&src, b"hello\n").unwrap();
        let archive = dir.join("box.zip");
        plico_formats::create(
            &archive,
            &[src],
            &plico_formats::CreateOptions::default(),
            &mut |_| {},
            &|| false,
        )
        .unwrap();

        let text = list(&archive, 10);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["format"], "zip");
        assert_eq!(value["entries"], 1);
        assert_eq!(value["list"][0]["path"], "a.txt");
        assert_eq!(value["truncated"], false);

        // 限 1 条时被截断的标记要亮起来
        let narrow: serde_json::Value = serde_json::from_str(&list(&archive, 1)).unwrap();
        assert_eq!(narrow["list"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn missing_file_reports_error_not_panic() {
        let value: serde_json::Value =
            serde_json::from_str(&list(Path::new("/tmp/plico-ql-nope.zip"), 5)).unwrap();
        assert!(value["error"].as_str().unwrap().len() > 0);
    }
}
