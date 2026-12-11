//! 最近打开 / 压缩记录。
//!
//! 存成 app data 下的一份小 JSON（最多各 30 条）。不引数据库：这里只需要
//! 「最近几条、点了能重开」，没必要为它拉一个 sqlite。

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::Manager;

const LIMIT: usize = 30;

/// 两条记录并发写会把 JSON 写坏，进程内串行即可。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub path: String,
    pub name: String,
    /// 归档条目数（打开）或打包的文件数（压缩）
    pub count: usize,
    pub bytes: u64,
    /// Unix 秒
    pub at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    #[serde(default)]
    pub opened: Vec<HistoryItem>,
    #[serde(default)]
    pub created: Vec<HistoryItem>,
}

fn file_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("history.json"))
}

pub fn load(app: &tauri::AppHandle) -> History {
    let Some(path) = file_path(app) else {
        return History::default();
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<History>(&text).ok())
        .unwrap_or_default()
}

pub fn save(app: &tauri::AppHandle, history: &History) {
    let Some(path) = file_path(app) else { return };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(history) {
        let _ = fs::write(path, text);
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 同一条目只保留最新一次，新的插到最前面，超出上限丢掉尾巴。
fn push_into(list: &mut Vec<HistoryItem>, item: HistoryItem) {
    list.retain(|existing| existing.path != item.path);
    list.insert(0, item);
    list.truncate(LIMIT);
}

pub fn record_opened(app: &tauri::AppHandle, path: &str, count: usize, bytes: u64) {
    let _guard = WRITE_LOCK.lock();
    let mut history = load(app);
    push_into(
        &mut history.opened,
        HistoryItem {
            path: path.to_string(),
            name: name_of(path),
            count,
            bytes,
            at: now(),
        },
    );
    save(app, &history);
}

pub fn record_created(app: &tauri::AppHandle, path: &str, count: usize, bytes: u64) {
    let _guard = WRITE_LOCK.lock();
    let mut history = load(app);
    push_into(
        &mut history.created,
        HistoryItem {
            path: path.to_string(),
            name: name_of(path),
            count,
            bytes,
            at: now(),
        },
    );
    save(app, &history);
}

pub fn clear(app: &tauri::AppHandle, kind: &str) {
    let _guard = WRITE_LOCK.lock();
    let mut history = load(app);
    match kind {
        "opened" => history.opened.clear(),
        "created" => history.created.clear(),
        _ => return,
    }
    save(app, &history);
}

fn name_of(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(path: &str) -> HistoryItem {
        HistoryItem {
            path: path.to_string(),
            name: name_of(path),
            count: 1,
            bytes: 0,
            at: 0,
        }
    }

    #[test]
    fn newest_first_and_deduped() {
        let mut list = Vec::new();
        push_into(&mut list, item("/a.zip"));
        push_into(&mut list, item("/b.zip"));
        push_into(&mut list, item("/a.zip"));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].path, "/a.zip");
        assert_eq!(list[1].path, "/b.zip");
    }

    #[test]
    fn capped_at_limit() {
        let mut list = Vec::new();
        for index in 0..LIMIT + 5 {
            push_into(&mut list, item(&format!("/{index}.zip")));
        }
        assert_eq!(list.len(), LIMIT);
        assert_eq!(list[0].path, format!("/{}.zip", LIMIT + 4));
    }
}