//! 断点续传的账本。
//!
//! 解压一跑就是十几分钟，中途退出、崩溃、被系统杀掉，下次还得从头来一遍。
//! 这里给每个解压任务记一份「进度日志」：
//!
//! ```text
//! ~/Library/Application Support/app.plico.desktop/jobs/<jobId>/
//!   meta.json   —— 源、目标目录、冲突策略、条目总数、开始时间
//!   done.log    —— 每写完一个条目追加一行（归档内路径），O_APPEND 追加写
//! ```
//!
//! 任务正常结束时整目录删掉；异常退出就留在那儿，下次启动由
//! `jobs_pending` 捞出来，用户点「继续」就从日志里没出现过的条目接着解。
//!
//! 为什么按条目而不是按字节：条目是原子的（临时文件 + rename，取消不留半截），
//! 记到条目边界就足够安全；按字节续传要改每个 reader 的写入路径，收益不值。

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::Manager;

/// 一条没跑完的解压记录。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub id: String,
    pub source: String,
    pub dest: String,
    /// `rename` / `skip` / `overwrite` / `ask`，续跑时一律按覆盖处理
    pub conflict: String,
    /// 条目总数（界面拿来算还剩多少）
    pub total: usize,
    /// 已经写完的条目数
    pub done: usize,
    /// Unix 秒
    pub started: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    id: String,
    source: String,
    dest: String,
    conflict: String,
    total: usize,
    started: u64,
}

/// 进程内串行化：两个任务同时记也不会写串。
static LOCK: Mutex<()> = Mutex::new(());

fn root(app: &tauri::AppHandle) -> Option<PathBuf> {
    let dir = app.path().app_data_dir().ok()?.join("jobs");
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn job_dir(app: &tauri::AppHandle, id: &str) -> Option<PathBuf> {
    let dir = root(app)?.join(id);
    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 开始记账。拿到的句柄交给解压线程，每写完一个条目调一次 `mark`。
pub struct Journal {
    dir: PathBuf,
    /// 攒一批再落盘：几万条的包逐条 fsync 会拖慢解压
    buffer: Mutex<Vec<String>>,
}

impl Journal {
    /// 起一条新记录（同名旧记录先清掉，免得两次尝试的进度混在一起）。
    pub fn begin(
        app: &tauri::AppHandle,
        id: &str,
        source: &str,
        dest: &str,
        conflict: &str,
        total: usize,
    ) -> Option<Journal> {
        let dir = job_dir(app, id)?;
        let _ = fs::remove_file(dir.join("done.log"));
        let meta = Meta {
            id: id.to_string(),
            source: source.to_string(),
            dest: dest.to_string(),
            conflict: conflict.to_string(),
            total,
            started: now_secs(),
        };
        let json = serde_json::to_string_pretty(&meta).ok()?;
        fs::write(dir.join("meta.json"), json).ok()?;
        Some(Journal {
            dir,
            buffer: Mutex::new(Vec::new()),
        })
    }

    /// 记一个已完成的条目。攒够 8 条才真正写一次盘：进程被强杀时
    /// 最多少记 8 个条目，续跑时它们会被重写一遍（覆盖，无副作用）。
    pub fn mark(&self, name: &str) {
        let mut buffer = match self.buffer.lock() {
            Ok(guard) => guard,
            Err(_) => return,
        };
        buffer.push(name.to_string());
        if buffer.len() < 8 {
            return;
        }
        let lines: Vec<String> = buffer.drain(..).collect();
        drop(buffer);
        self.append(&lines);
    }

    /// 把攒着的都写下去（任务结束时调，正常结束的话整条记录随即被删掉）。
    pub fn flush(&self) {
        let lines: Vec<String> = match self.buffer.lock() {
            Ok(mut buffer) => buffer.drain(..).collect(),
            Err(_) => return,
        };
        if !lines.is_empty() {
            self.append(&lines);
        }
    }

    fn append(&self, lines: &[String]) {
        let path = self.dir.join("done.log");
        let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) else {
            return;
        };
        let _guard = LOCK.lock();
        let mut block = String::new();
        for line in lines {
            // 条目名里理论上不会有换行（净化时已经处理），保险起见换掉
            block.push_str(&line.replace('\n', " "));
            block.push('\n');
        }
        let _ = file.write_all(block.as_bytes());
        let _ = file.flush();
    }

    /// 任务收尾：成功了就整目录删掉，失败了留着等续跑。
    pub fn finish(&self, keep: bool) {
        self.flush();
        if !keep {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// 列出所有没跑完的记录，最近开始的排前面。
pub fn pending(app: &tauri::AppHandle) -> Vec<Pending> {
    let Some(root) = root(app) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };

    let mut list: Vec<Pending> = Vec::new();
    for item in entries.flatten() {
        let dir = item.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join("meta.json")) else {
            continue;
        };
        let Ok(meta) = serde_json::from_str::<Meta>(&text) else {
            continue;
        };
        // 源已经不在了（被删 / 被移走）就没什么可续的，顺手清掉
        if !Path::new(&meta.source).exists() {
            let _ = fs::remove_dir_all(&dir);
            continue;
        }
        let done = read_done(&dir).len();
        // 一个条目都没解出来说明中断发生在刚开头，续跑和重跑没差别，也清掉
        if done == 0 {
            let _ = fs::remove_dir_all(&dir);
            continue;
        }
        list.push(Pending {
            id: meta.id,
            source: meta.source,
            dest: meta.dest,
            conflict: meta.conflict,
            total: meta.total,
            done,
            started: meta.started,
        });
    }
    list.sort_by(|a, b| b.started.cmp(&a.started));
    list
}

/// 读回这条记录已经写完了哪些条目。
pub fn done_set(app: &tauri::AppHandle, id: &str) -> HashSet<String> {
    let Some(dir) = job_dir(app, id) else {
        return HashSet::new();
    };
    read_done(&dir)
}

fn read_done(dir: &Path) -> HashSet<String> {
    let Ok(file) = File::open(dir.join("done.log")) else {
        return HashSet::new();
    };
    BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter(|line| !line.is_empty())
        .collect()
}

/// 丢掉一条记录（用户点「忽略」，或者续跑已经接管了这份进度）。
pub fn forget(app: &tauri::AppHandle, id: &str) {
    if let Some(dir) = job_dir(app, id) {
        let _ = fs::remove_dir_all(dir);
    }
}