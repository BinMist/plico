use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use plico_core::{ArchiveInfo, ConflictAsk, ConflictPolicy, Entry, ExtractOptions, Progress};
use tauri::{Emitter, Manager, State};

#[cfg(target_os = "macos")]
mod services;
#[cfg(target_os = "macos")]
mod notify_auth;
mod urlcmd;
mod history;
mod journal;
mod keychain;
#[cfg(target_os = "macos")]
mod chrome;
mod extensions;
mod prefs;
mod presets;
mod update;

/// 带路径启动时暂存的归档路径。
///
/// 用“前端来取”而不是“后端定时推”，是为了避开启动竞态：
/// 推送早于监听注册就会丢事件，而取一次不存在这个问题。
///
/// 多窗口之后按窗口 label 分开存：新窗口带路径打开时，只能由它自己取走。
#[derive(Default)]
struct PendingOpen(Mutex<HashMap<String, String>>);

#[tauri::command]
fn take_pending_open(
    window: tauri::WebviewWindow,
    state: State<'_, PendingOpen>,
) -> Option<String> {
    state
        .0
        .lock()
        .ok()
        .and_then(|mut slot| slot.remove(window.label()))
}

/// Finder 里一次选中多个文件「用 Plico 打开」时，事件可能成串到来、也可能早于
/// 前端监听注册。先全部攒在这里，前端收到一次信号就把整批取走——这样既能防丢，
/// 也能让「多个项目各自成包」拿到真正的一批，而不是被拆成几次单个处理。
#[derive(Default)]
struct PendingFiles(Mutex<Vec<String>>);

#[tauri::command]
fn take_pending_files(state: State<'_, PendingFiles>) -> Vec<String> {
    state
        .0
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default()
}

/// 读偏好设置。前端启动时取一次，设置面板改了再取。
#[tauri::command]
fn prefs_get(app: tauri::AppHandle) -> prefs::Prefs {
    prefs::load(&app)
}

/// 压缩预设：列表 / 保存（新建或覆盖）/ 删除，三个命令都回整份列表。
#[tauri::command]
fn presets_list(app: tauri::AppHandle) -> Vec<presets::Preset> {
    presets::load(&app)
}

#[tauri::command]
fn presets_save(app: tauri::AppHandle, preset: presets::Preset) -> Result<Vec<presets::Preset>, String> {
    presets::save(&app, preset)
}

#[tauri::command]
fn presets_delete(app: tauri::AppHandle, id: String) -> Result<Vec<presets::Preset>, String> {
    presets::delete(&app, &id)
}

/// 写偏好设置。返回回收过越界值的结果，前端以返回值为准刷新界面。
#[tauri::command]
fn prefs_set(app: tauri::AppHandle, prefs: prefs::Prefs) -> Result<prefs::Prefs, String> {
    let saved = prefs::save(&app, &prefs)?;
    // 设置窗改完，主窗/浏览窗也要立刻跟上（各自是独立的 WebView 上下文）
    let _ = app.emit("prefs://changed", &saved);
    Ok(saved)
}

/// 压缩密码是否已存在钥匙串里。
#[tauri::command]
fn password_saved() -> bool {
    keychain::has_password()
}

/// 把密码写进钥匙串，并打开「记住密码」。
#[tauri::command]
fn password_save(app: tauri::AppHandle, value: String) -> Result<(), String> {
    if value.trim().is_empty() {
        return password_clear(app);
    }
    keychain::save(value.trim())?;
    let mut prefs = prefs::load(&app);
    prefs.remember_password = true;
    prefs::save(&app, &prefs).map(|_| ())
}

/// 清掉钥匙串里的密码；`prefs.json` 里从来没有明文，只需翻开关。
#[tauri::command]
fn password_clear(app: tauri::AppHandle) -> Result<(), String> {
    keychain::clear()?;
    let mut prefs = prefs::load(&app);
    prefs.remember_password = false;
    prefs::save(&app, &prefs).map(|_| ())
}

/// 已打开的归档缓存。
///
/// 列表要分页，每次翻页都把归档重读一遍太浪费；条目表在打开时就已经解析好了，
/// 留在内存里按 offset/limit 切片即可。
///
/// 按窗口 label 分槽：多窗口时每个窗口看各自的归档，互不顶掉对方。
#[derive(Default)]
struct ArchiveCache {
    slots: Mutex<HashMap<String, WindowSlot>>,
}

#[derive(Default)]
struct WindowSlot {
    current: Option<Arc<CachedArchive>>,
    /// 当前筛选/排序下的行号序列，键是 query|sort|desc|collapsed。翻页时不必重算。
    view: Option<(String, Vec<usize>)>,
}

struct CachedArchive {
    path: String,
    info: ArchiveInfo,
    entries: Vec<Entry>,
    /// 加密头且还没解锁：条目为空，等带密码重开
    locked: bool,
    /// 是不是带着密码打开的。解锁态与锁定态不共用缓存，
    /// 否则重新打开同一个包会直接看到上次解锁的条目、却拿不到密码。
    unlocked: bool,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryPage {
    offset: usize,
    total: usize,
    entries: Vec<Entry>,
}

/// 取缓存里的归档；带密码时不允许命中锁定态，必须重新打开一次。
fn cached_archive(
    cache: &ArchiveCache,
    label: &str,
    path: &str,
    password: Option<&str>,
) -> Result<Arc<CachedArchive>, String> {
    // 最近记录里可能躺着已经删掉/移走的包。先给一句人话，别让
    // detect 探不到魔数后把它报成「暂不支持 unknown 格式」。
    if !Path::new(path).exists() {
        return Err(format!("文件不在了：{path}"));
    }

    let unlocked = password.map(|value| !value.is_empty()).unwrap_or(false);
    if let Ok(mut guard) = cache.slots.lock() {
        let slot = guard.entry(label.to_string()).or_default();
        if let Some(hit) = slot.current.as_ref() {
            if hit.path == path && hit.unlocked == unlocked {
                return Ok(hit.clone());
            }
        }
        // 换归档时行号序列一定失效，直接丢掉
        slot.view = None;
    }

    let reader = plico_formats::open_with_password(Path::new(path), password)
        .map_err(|e| e.to_string())?;
    let fresh = Arc::new(CachedArchive {
        path: path.to_string(),
        info: reader.info().clone(),
        entries: reader.entries().to_vec(),
        locked: reader.info().header_encrypted && reader.entries().is_empty(),
        unlocked,
    });
    if let Ok(mut guard) = cache.slots.lock() {
        guard.entry(label.to_string()).or_default().current = Some(fresh.clone());
    }
    Ok(fresh)
}

/// 窗口关掉后把它的槽位清掉，免得缓存跟着窗口数一起长。
fn drop_window_cache(cache: &ArchiveCache, label: &str) {
    if let Ok(mut guard) = cache.slots.lock() {
        guard.remove(label);
    }
}

/// 按筛选 + 排序得到行号序列。
///
/// 排序放在后端：一是翻页时顺序稳定，二是十万条排序在 Rust 里是毫秒级，
/// 前端只拿当前页，不需要把全量条目搬过去。
fn view_indices(
    cache: &ArchiveCache,
    label: &str,
    archive: &CachedArchive,
    query: &str,
    sort: Option<&str>,
    desc: bool,
    collapsed: &[String],
) -> Vec<usize> {
    // key 必须带归档路径：换了包之后条目数会变，复用旧行号会越界；
    // 折叠状态同样参与 key，否则收起的目录还会留在序列里
    let mut folded = collapsed.to_vec();
    folded.sort();
    let key = format!(
        "{}|{query}|{}|{desc}|{}",
        archive.path,
        sort.unwrap_or("-"),
        folded.join(",")
    );
    if let Ok(guard) = cache.slots.lock() {
        if let Some((cached_key, indices)) = guard.get(label).and_then(|slot| slot.view.as_ref()) {
            if cached_key == &key {
                return indices.clone();
            }
        }
    }

    let needle = query.trim().to_lowercase();
    let mut indices: Vec<usize> = archive
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| needle.is_empty() || entry.path.to_lowercase().contains(&needle))
        // 收起的目录行留着（三角改成朝右），只把底下的条目藏掉
        .filter(|(_, entry)| {
            !folded
                .iter()
                .any(|dir| entry.path.starts_with(&format!("{dir}/")))
        })
        .map(|(index, _)| index)
        .collect();

    if let Some(field) = sort {
        match field {
            "size" => indices.sort_by_key(|&i| archive.entries[i].size),
            "compressed" => indices.sort_by_key(|&i| archive.entries[i].compressed),
            _ => indices.sort_by(|&a, &b| {
                archive.entries[a]
                    .path
                    .to_lowercase()
                    .cmp(&archive.entries[b].path.to_lowercase())
            }),
        }
        if desc {
            indices.reverse();
        }
    }

    if let Ok(mut guard) = cache.slots.lock() {
        guard.entry(label.to_string()).or_default().view = Some((key, indices.clone()));
    }
    indices
}

/// 一个任务的控制块：取消 + 暂停。
///
/// 暂停不是真的挂起线程，而是让 `should_cancel` 这个每一条目都会问一次的回调
/// 在原地睡到恢复——引擎那侧完全不用改，代价是暂停点落在条目/块边界上。
struct JobControl {
    cancel: AtomicBool,
    paused: AtomicBool,
}

impl JobControl {
    fn new() -> Self {
        Self {
            cancel: AtomicBool::new(false),
            paused: AtomicBool::new(false),
        }
    }

    /// 供库里的 `should_cancel` 用：暂停时原地等着，取消时立刻返回 true。
    fn should_stop(&self) -> bool {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return true;
            }
            if !self.paused.load(Ordering::Relaxed) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }
}

/// 运行中的任务：job_id → 控制块。
#[derive(Clone, Default)]
struct Jobs(Arc<Mutex<HashMap<String, Arc<JobControl>>>>);

/// 撞名询问的一次问答：解压线程把 Sender 放进来，前端通过命令把答复塞回去。
struct ConflictSink {
    tx: std::sync::mpsc::Sender<(ConflictPolicy, bool)>,
    rx: Mutex<std::sync::mpsc::Receiver<(ConflictPolicy, bool)>>,
}

/// 正在等答复的解压任务：jobId → 槽位。
struct Conflicts(Arc<Mutex<HashMap<String, Arc<ConflictSink>>>>);

impl Default for Conflicts {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(HashMap::new())))
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ConflictQuestion {
    job_id: String,
    path: String,
}

/// 前端点了冲突对话框的某个按钮。
#[tauri::command]
fn answer_conflict(
    conflicts: State<'_, Conflicts>,
    job_id: String,
    choice: ConflictPolicy,
    apply_all: bool,
) -> bool {
    let sink = conflicts.0.lock().ok().and_then(|map| map.get(&job_id).cloned());
    match sink {
        Some(sink) => sink.tx.send((choice, apply_all)).is_ok(),
        None => false,
    }
}

static JOB_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_job_id() -> String {
    format!("job-{}", JOB_SEQ.fetch_add(1, Ordering::Relaxed))
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct JobProgress {
    job_id: String,
    files_done: usize,
    files_total: usize,
    bytes_done: u64,
    bytes_total: u64,
    current: String,
    /// 最近一段的平均速度（字节/秒），前端拿来显示速率和剩余时间
    speed: f64,
    /// 预估还要多少秒；总量未知或者刚开始跑时为 None
    eta_seconds: Option<f64>,
}

/// 进度节流 + 速度估算：两个任务的进度回调都用它，免得各写一份。
///
/// 速度用指数滑动平均，避免 80ms 窗口里数字乱跳；第一次量到有效数据之前
/// 宁可不出数，也不要给用户一个「还剩 3 小时」的假预估。
struct ProgressEmitter {
    window: tauri::WebviewWindow,
    job_id: String,
    last: Instant,
    prev_at: Instant,
    prev_bytes: u64,
    speed: f64,
}

impl ProgressEmitter {
    fn new(window: tauri::WebviewWindow, job_id: String) -> Self {
        let now = Instant::now();
        Self {
            window,
            job_id,
            last: now,
            prev_at: now,
            prev_bytes: 0,
            speed: 0.0,
        }
    }

    fn emit(&mut self, p: Progress) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.prev_at).as_secs_f64();
        if p.bytes_done >= self.prev_bytes && elapsed > 0.12 {
            let instant = (p.bytes_done - self.prev_bytes) as f64 / elapsed;
            self.speed = if self.speed <= 0.0 {
                instant
            } else {
                self.speed * 0.65 + instant * 0.35
            };
            self.prev_at = now;
            self.prev_bytes = p.bytes_done;
        }

        let finished = p.bytes_total > 0 && p.bytes_done >= p.bytes_total;
        // 每 80ms 一次，但最后一条必须发出去，否则进度条停在 99%
        if !finished && self.last.elapsed() < Duration::from_millis(80) {
            return;
        }
        self.last = now;

        let remaining = p.bytes_total.saturating_sub(p.bytes_done) as f64;
        let eta = if self.speed > 64.0 * 1024.0 && remaining > 0.0 && !finished {
            Some(remaining / self.speed)
        } else {
            None
        };

        let _ = self.window.emit(
            "job://progress",
            JobProgress {
                job_id: self.job_id.clone(),
                files_done: p.files_done,
                files_total: p.files_total,
                bytes_done: p.bytes_done,
                bytes_total: p.bytes_total,
                current: p.current,
                speed: self.speed,
                eta_seconds: eta,
            },
        );
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct JobDone {
    job_id: String,
    files: usize,
    bytes: u64,
    skipped: usize,
    unsafe_entries: usize,
    /// 压缩任务的实际落盘路径（可能因同名改成 `xxx (1).zip`）；解压为 None
    #[serde(skip_serializing_if = "Option::is_none")]
    dest: Option<String>,
    /// 分成了几卷，0 表示没分割
    #[serde(default)]
    parts: usize,
    /// 实际产生的所有文件（分卷各段 / each 模式的多个包）
    #[serde(default)]
    outputs: Vec<String>,
    /// 已删除的源个数
    #[serde(default)]
    deleted: usize,
    /// `each` 模式下没建成的源个数
    #[serde(default)]
    failed: usize,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct JobFailed {
    job_id: String,
    message: String,
}

/// 只读归档头部信息：条目数、总大小、是否加密。
///
/// 打开成功顺手记一条「最近打开」——失败的不记，免得列表里堆着打不开的路径。
#[tauri::command]
fn archive_info(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    cache: State<'_, ArchiveCache>,
    path: String,
    password: Option<String>,
) -> Result<ArchiveInfo, String> {
    let archive = cached_archive(&cache, window.label(), &path, password.as_deref())?;
    let info = archive.info.clone();
    history::record_opened(&app, &path, info.entry_count, info.total_size);
    Ok(info)
}

/// 属性面板的「技术细节」：压缩方法、固实、块数、分卷数、CRC。
///
/// 单独一条命令而不是塞进 `archive_info`：这些字段要起一次 `7zz` 才拿得到，
/// 而打开一个包时不该为几行说明多等一次进程启动。
#[tauri::command]
fn archive_properties(path: String, password: Option<String>) -> serde_json::Value {
    let technical =
        plico_formats::technical::probe(std::path::Path::new(&path), password.as_deref());
    serde_json::to_value(technical).unwrap_or(serde_json::Value::Null)
}

#[tauri::command]
fn history_list(app: tauri::AppHandle) -> history::History {
    history::load(&app)
}

#[tauri::command]
fn history_clear(app: tauri::AppHandle, kind: String) {
    history::clear(&app, &kind);
}

/// 分页取条目。
///
/// 十万条归档也不会一次性过 IPC：默认每页 500 条，不传 limit 时按整页返回。
#[tauri::command]
fn archive_list(
    window: tauri::WebviewWindow,
    cache: State<'_, ArchiveCache>,
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
    query: Option<String>,
    sort: Option<String>,
    desc: Option<bool>,
    collapsed: Option<Vec<String>>,
    password: Option<String>,
) -> Result<EntryPage, String> {
    let archive = cached_archive(&cache, window.label(), &path, password.as_deref())?;
    let indices = view_indices(
        &cache,
        window.label(),
        &archive,
        query.as_deref().unwrap_or(""),
        sort.as_deref(),
        desc.unwrap_or(false),
        collapsed.as_deref().unwrap_or(&[]),
    );

    let total = indices.len();
    let offset = offset.unwrap_or(0).min(total);
    let limit = limit.unwrap_or(500).clamp(1, 5000);
    let end = (offset + limit).min(total);
    Ok(EntryPage {
        offset,
        total,
        entries: indices[offset..end]
            .iter()
            .map(|&i| archive.entries[i].clone())
            .collect(),
    })
}

/// 当前视图里的全部文件路径，「全选」用。
///
/// 和 `archive_list` 共用视图索引，所以筛选、排序、折叠的结果一致；
/// 目录不单独返回——勾文件时目录的勾选状态由子孙推出。
#[tauri::command]
fn archive_paths(
    window: tauri::WebviewWindow,
    cache: State<'_, ArchiveCache>,
    path: String,
    query: Option<String>,
    sort: Option<String>,
    desc: Option<bool>,
    collapsed: Option<Vec<String>>,
    password: Option<String>,
) -> Result<Vec<String>, String> {
    let archive = cached_archive(&cache, window.label(), &path, password.as_deref())?;
    let indices = view_indices(
        &cache,
        window.label(),
        &archive,
        query.as_deref().unwrap_or(""),
        sort.as_deref(),
        desc.unwrap_or(false),
        collapsed.as_deref().unwrap_or(&[]),
    );
    Ok(indices
        .iter()
        .filter(|&&i| !archive.entries[i].is_dir)
        .map(|&i| archive.entries[i].path.clone())
        .collect())
}

/// 单个条目的内容，供预览面板使用。
///
/// 二进制统一走 base64：Tauri 的 JSON IPC 传数字数组会把 8MB 撑成几十 MB 文本，
/// 前端还要再转一遍。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryPreview {
    path: String,
    size: u64,
    /// 是否因为超过上限被截断
    truncated: bool,
    /// 内容是合法 UTF-8，前端可以直接按文本渲染
    is_text: bool,
    base64: String,
}

#[tauri::command]
fn archive_entry(
    path: String,
    entry: String,
    limit: Option<usize>,
    password: Option<String>,
) -> Result<EntryPreview, String> {
    let reader = plico_formats::open_with_password(Path::new(&path), password.as_deref())
        .map_err(|e| e.to_string())?;
    let max = limit.unwrap_or(8 * 1024 * 1024).min(64 * 1024 * 1024);
    let bytes = reader
        .read_entry(&entry, Some(max + 1), password.as_deref())
        .map_err(|e| e.to_string())?;
    let truncated = bytes.len() > max;
    let bytes = if truncated { bytes[..max].to_vec() } else { bytes };

    Ok(EntryPreview {
        path: entry,
        size: bytes.len() as u64,
        truncated,
        is_text: std::str::from_utf8(&bytes).is_ok(),
        base64: BASE64.encode(&bytes),
    })
}

/// 系统里有没有能写 RAR 的 `rar` 命令行。
///
/// RAR 是专有格式，7-Zip 只能读不能写，RARLAB 的 `rar` 又不能随包分发
/// （许可不允许），所以这条只用来决定界面上「RAR」这一项显不显示。
#[tauri::command]
fn rar_available() -> bool {
    plico_formats::rar_cli::find_rar().is_some()
}

/// 通知授权状态；`request` 为真时先弹一次系统授权框。
#[tauri::command]
fn notification_permission(request: bool) -> String {
    #[cfg(target_os = "macos")]
    {
        if request {
            notify_auth::request()
        } else {
            notify_auth::status()
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request;
        "granted".to_string()
    }
}

/// 打开系统设置里的通知面板：用户拒过之后只能到那儿改。
#[tauri::command]
fn open_notification_settings() {
    #[cfg(target_os = "macos")]
    notify_auth::open_settings();
}

/// 校验结果：能过就给条数，过不去就把第一个坏在哪说清楚。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReport {
    bytes: u64,
}

/// 上次没跑完的解压：启动时列一次，用户在任务列表里点「继续」。
#[tauri::command]
fn jobs_pending(app: tauri::AppHandle) -> Vec<journal::Pending> {
    journal::pending(&app)
}

/// 忽略一条没跑完的记录（用户不想续了）。
#[tauri::command]
fn jobs_drop(app: tauri::AppHandle, id: String) {
    journal::forget(&app, &id);
}

/// 从上次断的地方接着解。
///
/// 传进来的 `id` 是账本里的记录 id，不是 job id；新任务是另一个 job。
#[tauri::command]
fn jobs_resume(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    jobs: State<'_, Jobs>,
    conflicts: State<'_, Conflicts>,
    id: String,
    password: Option<String>,
) -> Result<String, String> {
    let record = journal::pending(&app)
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "这条记录已经不在了".to_string())?;
    start_extract(
        app,
        window,
        jobs.0.clone(),
        conflicts.0.clone(),
        record.source,
        record.dest,
        // 续传一律覆盖：剩下的条目上次没落地，不存在撞名问题
        ConflictPolicy::Overwrite,
        None,
        password,
        Some(id),
    )
}

/// 手动校验一个归档（读一遍全部内容，比对声明的校验和）。
///
/// 打包后自动校验走的是压缩命令里的 `verify` 选项；这里是用户主动点的那次，
/// 所以放后台线程跑，前端只负责显示「校验中」。
#[tauri::command]
async fn verify_archive(
    app: tauri::AppHandle,
    path: String,
    password: Option<String>,
) -> Result<VerifyReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let password = password
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                if prefs::load(&app).remember_password {
                    keychain::read()
                } else {
                    None
                }
            });
        let bytes = plico_formats::verify(
            Path::new(&path),
            password.as_deref(),
            &mut |_| {},
            &|| false,
        )
        .map_err(|err| err.to_string())?;
        Ok(VerifyReport { bytes })
    })
    .await
    .map_err(|err| format!("校验线程出错：{err}"))?
}

/// 面板里预览“最终会存到哪”：同名已存在时返回加序号后的路径。
#[tauri::command]
fn resolve_archive_path(dest: String) -> String {
    plico_formats::resolve_output_path(Path::new(&dest))
        .to_string_lossy()
        .to_string()
}

/// 启动压缩任务，立刻返回 job_id；进度与结果复用 job:// 系列事件。
#[derive(serde::Serialize)]
struct Neighbor {
    index: usize,
    path: String,
}

/// 在当前视图里取相对 `entry` 上下挪 `delta` 行的条目，用于 ↑/↓ 逐行移动。
#[tauri::command]
fn archive_neighbor(
    window: tauri::WebviewWindow,
    cache: State<'_, ArchiveCache>,
    path: String,
    entry: String,
    delta: i64,
    query: Option<String>,
    sort: Option<String>,
    desc: Option<bool>,
    collapsed: Option<Vec<String>>,
    password: Option<String>,
) -> Result<Option<Neighbor>, String> {
    let archive = cached_archive(&cache, window.label(), &path, password.as_deref())?;
    let indices = view_indices(
        &cache,
        window.label(),
        &archive,
        query.as_deref().unwrap_or(""),
        sort.as_deref(),
        desc.unwrap_or(false),
        collapsed.as_deref().unwrap_or(&[]),
    );
    if indices.is_empty() {
        return Ok(None);
    }

    let current = if entry.is_empty() {
        None
    } else {
        archive
            .entries
            .iter()
            .position(|item| item.path == entry)
            .and_then(|raw| indices.iter().position(|&index| index == raw))
    };

    let target = match current {
        Some(position) => {
            // 越界就钳在首尾：普通 ↑/↓ 到头停住，⌘↑/⌘↓ 一次传极大值直接跳首尾
            (position as i64)
                .saturating_add(delta)
                .clamp(0, indices.len() as i64 - 1) as usize
        }
        // 没有选中时：↓ 落到第一行，↑ 落到最后一行
        None if delta >= 0 => 0,
        None => indices.len() - 1,
    };

    let index = indices[target];
    Ok(Some(Neighbor {
        index: target,
        path: archive.entries[index].path.clone(),
    }))
}

#[derive(serde::Serialize)]
struct DragItem {
    name: String,
    path: String,
}

/// 把要拖出去的条目先解到临时目录，返回它们的真实磁盘路径。
///
/// webview 拖到访达只能给文件 URL，所以必须先把条目落地；同一组条目按
/// 归档路径 + 条目集合做键，重复拖拽直接命中上次的目录。
/// 拖拽落地的临时目录按「归档 + 选中组合」累积，启动时清掉超过保留天数的（默认一天）。
/// 建目录/解压都会刷新 mtime，所以判断的是最后一次使用时间。
fn cleanup_drag_cache(max_age: std::time::Duration) {
    let root = std::env::temp_dir().join("plico-drag");
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_dir() {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        let Ok(age) = now.duration_since(modified) else { continue };
        if age < max_age {
            continue;
        }
        let _ = std::fs::remove_dir_all(&path);
    }
}

/// 分卷拼接出来的 `plico-split-*.bin` 用完不删，靠启动时按年龄扫。
///
/// 拼好的整包还留着是因为同一份分卷可能被反复打开（解压、测试、再解压），
/// 但没人清就等于每次解分卷都在 /tmp 里留一份原大小的副本。
fn cleanup_split_cache(max_age: std::time::Duration) {
    let root = std::env::temp_dir();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        // 拼接缓存是文件；`plico-extract-only-dir-*` 是旧版本留下的目录，现在没人写了
        let is_split = name.starts_with("plico-split-") && name.ends_with(".bin");
        let is_stale_dir = name.starts_with("plico-extract-only-dir-");
        if !is_split && !is_stale_dir {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if is_split && !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        let Ok(age) = now.duration_since(modified) else { continue };
        if age < max_age {
            continue;
        }
        let _ = if is_split {
            std::fs::remove_file(entry.path())
        } else {
            std::fs::remove_dir_all(entry.path())
        };
    }
}

#[tauri::command]
fn prepare_drag(
    path: String,
    entries: Vec<String>,
    password: Option<String>,
) -> Result<Vec<DragItem>, String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let mut sorted = entries.clone();
    sorted.sort();
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    sorted.hash(&mut hasher);
    let dir = std::env::temp_dir()
        .join("plico-drag")
        .join(format!("{:x}", hasher.finish()));
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;

    let options = ExtractOptions {
        dest: dir.clone(),
        // 拖拽要的是稳定路径，撞名直接覆盖上一次的残留
        conflict: ConflictPolicy::Overwrite,
        preserve_mode: false,
        keep_xattrs: false,
        password,
        only: Some(entries.clone()),
        root_remap: None,
        on_conflict: None,
        skip_entries: None,
        on_entry_done: None,
    };
    plico_formats::extract(Path::new(&path), &options, &mut |_| {}, &|| false)
        .map_err(|err| err.to_string())?;

    let mut items = Vec::new();
    for entry in &entries {
        let trimmed = entry.trim_end_matches('/');
        let candidate = dir.join(trimmed);
        let actual = if candidate.exists() {
            candidate
        } else {
            dir.join(trimmed.rsplit('/').next().unwrap_or(trimmed))
        };
        if !actual.exists() {
            continue;
        }
        let name = actual
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| trimmed.to_string());
        items.push(DragItem {
            name,
            path: actual.to_string_lossy().to_string(),
        });
    }
    Ok(items)
}

/// 写系统剪贴板。走 pbcopy 而不是 navigator.clipboard：
/// webview 里没有用户手势时写剪贴板会被拒，右键菜单点进来也可能丢手势。
#[tauri::command]
fn copy_to_clipboard(text: String) -> Result<(), String> {
    use std::io::Write;
    let mut child = std::process::Command::new("pbcopy")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| err.to_string())?;
    if let Some(stdin) = child.stdin.as_mut() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|err| err.to_string())?;
    }
    child.wait().map_err(|err| err.to_string())?;
    Ok(())
}

/// 在访达里选中这个文件（右键菜单的「在访达中显示」）。
#[tauri::command]
fn reveal_in_finder(path: String) -> Result<(), String> {
    std::process::Command::new("open")
        .arg("-R")
        .arg(&path)
        .spawn()
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 把单条解到临时目录，再交给系统默认应用打开。
/// PDF 走这条路才能翻页、缩放（WKWebView 里嵌的 PDF 没有控件）。
#[tauri::command]
fn open_entry_externally(
    path: String,
    entry: String,
    password: Option<String>,
) -> Result<(), String> {
    let dir = std::env::temp_dir().join("plico-preview");
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let options = ExtractOptions {
        dest: dir.clone(),
        conflict: ConflictPolicy::Overwrite,
        preserve_mode: false,
        keep_xattrs: false,
        password,
        only: Some(vec![entry.clone()]),
        root_remap: None,
        on_conflict: None,
        skip_entries: None,
        on_entry_done: None,
    };
    plico_formats::extract(
        Path::new(&path),
        &options,
        &mut |_| {},
        &|| false,
    )
    .map_err(|err| err.to_string())?;

    // 解出来的位置取决于包内层级：先试原路径，再试 basename
    let name = entry.rsplit('/').next().unwrap_or(&entry).to_string();
    let target = [dir.join(&entry), dir.join(&name)]
        .into_iter()
        .find(|candidate| candidate.exists())
        .ok_or_else(|| format!("解压后找不到 {entry}"))?;
    // 明确交给「预览」：默认 PDF 应用可能是 WPS 之类，翻页体验不如系统预览
    std::process::Command::new("open")
        .arg("-a")
        .arg("Preview")
        .arg(&target)
        .spawn()
        .map_err(|err| err.to_string())?;
    Ok(())
}

/// 任务跑完、而窗口不在前面时发一条系统通知。
///
/// 大包解到一半去干别的，回来才发现早就好了——这条只是把结果递到通知中心，
/// 窗口在前台就不打扰。
fn notify_finished(window: &tauri::WebviewWindow, kind: &str, name: &str, files: usize) {
    use tauri_plugin_notification::NotificationExt;

    if window.is_focused().unwrap_or(false) {
        return;
    }
    let app = window.app_handle().clone();
    let zh = prefs::locale(&app) == "zh";
    let short = std::path::Path::new(name)
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let body = if kind == "create" {
        if zh {
            format!("已创建 {short}")
        } else {
            format!("Created {short}")
        }
    } else if zh {
        format!("已解压 {short}（{files} 个文件）")
    } else {
        format!("Extracted {short} ({files} files)")
    };
    let _ = app
        .notification()
        .builder()
        .title("Plico")
        .body(body)
        .show();
}

#[tauri::command]
fn create_archive(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    jobs: State<'_, Jobs>,
    sources: Vec<String>,
    dest: String,
    format: String,
    level: u32,
    // 7z 固实压缩（-ms=on）
    solid: Option<bool>,
    // 7z 连文件名一起加密（-mhe=on）
    header_encryption: Option<bool>,
    // 符号链接：skip / store（仅 7z）/ follow
    symlinks: Option<String>,
    password: Option<String>,
    // 分卷大小（字节），None 或 0 表示不分割
    split: Option<u64>,
    // 跳过 .DS_Store / ._* 这类 Mac 元数据
    exclude_mac: Option<bool>,
    // 把 Finder 标签、资源叉等扩展属性一起打进包（zip / tar 有效）
    keep_xattrs: Option<bool>,
    // 归档成功后删除源
    delete_source: Option<bool>,
    // 每个源单独打一个包
    each: Option<bool>,
    // 写完回读校验
    verify: Option<bool>,
    // 压缩线程数上限，None / 0 交给引擎决定
    threads: Option<u32>,
    // 自定义排除规则（`*` / `?` 通配，按路径与文件名两套口径匹配）
    exclude: Option<Vec<String>>,
) -> Result<String, String> {
    let output_format = match format.as_str() {
        "zip" => plico_formats::OutputFormat::Zip,
        "7z" => plico_formats::OutputFormat::SevenZ,
        "rar" => plico_formats::OutputFormat::Rar,
        "tar" => plico_formats::OutputFormat::Tar,
        "tar.gz" => plico_formats::OutputFormat::TarGz,
        "tar.bz2" => plico_formats::OutputFormat::TarBz2,
        "tar.xz" => plico_formats::OutputFormat::TarXz,
        "tar.zst" => plico_formats::OutputFormat::TarZst,
        // 单文件流：GUI 面板没做入口，但命令层留着，方便别处调用
        "gz" => plico_formats::OutputFormat::Gz,
        "bz2" => plico_formats::OutputFormat::Bz2,
        "xz" => plico_formats::OutputFormat::Xz,
        "zst" => plico_formats::OutputFormat::Zstd,
        "lzma" => plico_formats::OutputFormat::Lzma,
        "lz" | "lzip" => plico_formats::OutputFormat::Lzip,
        "br" | "brotli" => plico_formats::OutputFormat::Brotli,
        "lz4" => plico_formats::OutputFormat::Lz4,
        other => return Err(format!("不支持写入 {other} 格式")),
    };
    if sources.is_empty() {
        return Err("没有要归档的文件".to_string());
    }

    let job_id = next_job_id();
    let control = Arc::new(JobControl::new());
    if let Ok(mut map) = jobs.0.lock() {
        map.insert(job_id.clone(), control.clone());
    }

    let window = window.clone();
    let registry = jobs.0.clone();
    let id = job_id.clone();
    std::thread::spawn(move || {
        let mut progress = ProgressEmitter::new(window.clone(), id.clone());
        let mut on_progress = |p: Progress| progress.emit(p);

        let symlinks = match symlinks.as_deref() {
            Some("store") => plico_formats::SymlinkPolicy::Store,
            Some("follow") => plico_formats::SymlinkPolicy::Follow,
            _ => plico_formats::SymlinkPolicy::Skip,
        };
        // 前端不再传明文密码：设过「记住密码」就从钥匙串取，传了具体值就用传的
        let password = password
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .or_else(|| {
                if prefs::load(&app).remember_password {
                    keychain::read()
                } else {
                    None
                }
            });
        let options = plico_formats::CreateOptions {
            format: output_format,
            level: level.min(9),
            solid: solid.unwrap_or(false),
            symlinks,
            preserve_mode: true,
            password,
            // 只有 7z 有文件名加密；别的格式开了也没意义，直接丢掉
            header_encryption: output_format == plico_formats::OutputFormat::SevenZ
                && header_encryption.unwrap_or(false),
            split: split.filter(|size| *size > 0),
            exclude_mac: exclude_mac.unwrap_or(true),
            keep_xattrs: keep_xattrs.unwrap_or(true),
            delete_source: delete_source.unwrap_or(false),
            threads: threads.filter(|n| *n > 0),
            exclude: exclude
                .unwrap_or_default()
                .into_iter()
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
            each: each.unwrap_or(false),
            verify: verify.unwrap_or(false),
        };
        let paths: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
        let gate = control.clone();
        let should_cancel = move || gate.should_stop();

        let result = plico_formats::create(
            Path::new(&dest),
            &paths,
            &options,
            &mut on_progress,
            &should_cancel,
        );

        match result {
            Ok(report) => {
                if let Some(first) = report.outputs.first() {
                    history::record_created(
                        &app,
                        &first.to_string_lossy(),
                        report.files,
                        report.bytes,
                    );
                    refresh_menu(&app);
                }
                let _ = window.emit(
                    "job://done",
                    JobDone {
                        job_id: id.clone(),
                        files: report.files,
                        bytes: report.bytes,
                        skipped: report.skipped,
                        unsafe_entries: 0,
                        dest: Some(report.dest.to_string_lossy().to_string()),
                        parts: report.parts,
                        outputs: report
                            .outputs
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect(),
                        deleted: report.deleted,
                        failed: report.failed,
                    },
                );
                notify_finished(&window, "create", &report.dest.to_string_lossy(), report.files);
            }
            Err(err) => {
                let _ = window.emit(
                    "job://error",
                    JobFailed {
                        job_id: id.clone(),
                        message: err.to_string(),
                    },
                );
            }
        }

        if let Ok(mut map) = registry.lock() {
            map.remove(&id);
        }
    });

    Ok(job_id)
}

/// 启动解压任务，立刻返回 job_id；进度与结果通过事件回推。
#[tauri::command]
fn extract_archive(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    jobs: State<'_, Jobs>,
    conflicts: State<'_, Conflicts>,
    path: String,
    dest: String,
    conflict: ConflictPolicy,
    // 只解这些条目；不传表示整包解压
    only: Option<Vec<String>>,
    password: Option<String>,
) -> Result<String, String> {
    start_extract(app, window, jobs.0.clone(), conflicts.0.clone(), path, dest, conflict, only, password, None)
}

/// 解压任务的实际启动函数。`resume` 里带的是上次已经写完的条目集合——
/// 非空时这一趟就是断点续传。
#[allow(clippy::too_many_arguments)]
fn start_extract(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
    jobs: Arc<Mutex<HashMap<String, Arc<JobControl>>>>,
    conflict_registry: Arc<Mutex<HashMap<String, Arc<ConflictSink>>>>,
    path: String,
    dest: String,
    conflict: ConflictPolicy,
    only: Option<Vec<String>>,
    password: Option<String>,
    resume: Option<String>,
) -> Result<String, String> {
    let job_id = next_job_id();
    let control = Arc::new(JobControl::new());

    if let Ok(mut map) = jobs.lock() {
        map.insert(job_id.clone(), control.clone());
    }

    let window = window.clone();
    let registry = jobs.clone();
    let app_handle = app.clone();
    let id = job_id.clone();
    // 线程里要用它写通知（dest 在闭包里被移动过，这里先留一份显示名）
    let notify_name = path.clone();
    std::thread::spawn(move || {
        let mut progress = ProgressEmitter::new(window.clone(), id.clone());
        let mut on_progress = |p: Progress| progress.emit(p);

        // 断点续传：先把上一趟写完的条目读出来，再把旧记录作废；
        // 这一趟自己也记一份，下次中断还能接着续。
        let skip: Option<Arc<std::collections::HashSet<String>>> = match &resume {
            Some(old_id) => {
                let set = journal::done_set(&app_handle, old_id);
                journal::forget(&app_handle, old_id);
                (!set.is_empty()).then(|| Arc::new(set))
            }
            None => None,
        };
        let log = journal::Journal::begin(&app_handle, &id, &path, &dest, "overwrite", 0)
            .map(Arc::new);

        // 撞名问一句：把问题发给前端，原地等答复；期间按取消键就按「跳过」收场
        let ask_registry = conflict_registry.clone();
        let ask_id = id.clone();
        let ask_window = window.clone();
        let ask_control = control.clone();
        let sticky = Arc::new(Mutex::new(None::<ConflictPolicy>));
        let on_conflict: ConflictAsk = Arc::new(move |target: &std::path::Path| {
            if let Ok(held) = sticky.lock() {
                if let Some(choice) = *held {
                    return choice;
                }
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let sink = Arc::new(ConflictSink {
                tx,
                rx: Mutex::new(rx),
            });
            if let Ok(mut map) = ask_registry.lock() {
                map.insert(ask_id.clone(), sink.clone());
            }
            let _ = ask_window.emit(
                "job://conflict",
                ConflictQuestion {
                    job_id: ask_id.clone(),
                    path: target.to_string_lossy().to_string(),
                },
            );
            // 每 200ms 醒一次：取消时要能立刻退出，不能干等满两分钟
            let deadline = Instant::now() + Duration::from_secs(120);
            let mut answer = None;
            while Instant::now() < deadline {
                if ask_control.should_stop() {
                    break;
                }
                match sink.rx.lock() {
                    Ok(rx) => match rx.recv_timeout(Duration::from_millis(200)) {
                        Ok(reply) => {
                            answer = Some(reply);
                            break;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    },
                    Err(_) => break,
                }
            }
            if let Ok(mut map) = ask_registry.lock() {
                map.remove(&ask_id);
            }
            let (choice, apply_all) = answer.unwrap_or((ConflictPolicy::Rename, false));
            if apply_all {
                if let Ok(mut held) = sticky.lock() {
                    *held = Some(choice);
                }
            }
            choice
        });

        // 续传时一律按覆盖写：已完成的条目靠 skip 集合挡掉，剩下的条目
        // 上次压根没落地，不存在撞名；用 Rename 反而会因为目标根目录已经
        // 存在（那是我们自己建的）把整包解到 `x (1)` 里去。
        let effective = if skip.is_some() { ConflictPolicy::Overwrite } else { conflict };
        let mut options = ExtractOptions {
            dest: PathBuf::from(&dest),
            conflict: effective,
            preserve_mode: true,
            keep_xattrs: true,
            password,
            only: only.clone(),
            root_remap: None,
            on_conflict: None,
            skip_entries: skip,
            on_entry_done: None,
        };
        if effective == ConflictPolicy::Ask {
            options.on_conflict = Some(on_conflict);
        }
        if let Some(log) = &log {
            let sink = log.clone();
            options.on_entry_done = Some(Arc::new(move |name: &str| sink.mark(name)));
        }
        let gate = control.clone();
        let should_cancel = move || gate.should_stop();

        let result = plico_formats::extract(Path::new(&path), &options, &mut on_progress, &should_cancel);
        let finished_ok = result.is_ok();

        match result {
            Ok(report) => {
                // 解压成功才记「最近打开」，失败的不进列表
                history::record_opened(&app, &path, report.files, report.bytes);
                // 菜单里的列表要跟着变，set_menu 只能在主线程干
                refresh_menu(&app);
                // 解压完顺手在访达里定位目标目录：偏好在设置里，默认关
                if prefs::load(&app).reveal_after_extract {
                    let _ = std::process::Command::new("open")
                        .arg("-R")
                        .arg(&dest)
                        .spawn();
                }
                let _ = window.emit(
                    "job://done",
                    JobDone {
                        job_id: id.clone(),
                        files: report.files,
                        bytes: report.bytes,
                        skipped: report.skipped,
                        unsafe_entries: report.unsafe_entries,
                        dest: None,
                        parts: 0,
                        outputs: Vec::new(),
                        deleted: 0,
                        failed: 0,
                    },
                );
                notify_finished(&window, "extract", &notify_name, report.files);
            }
            Err(err) => {
                let _ = window.emit(
                    "job://error",
                    JobFailed {
                        job_id: id.clone(),
                        message: err.to_string(),
                    },
                );
            }
        }

        // 成功就抹掉账本；失败 / 取消留着，下次启动还能接着解。
        // 一个条目都没写成时 pending() 会自己把空记录清掉，不会留垃圾。
        if let Some(log) = log {
            log.finish(!finished_ok);
        }

        if let Ok(mut map) = registry.lock() {
            map.remove(&id);
        }
    });

    Ok(job_id)
}

static WINDOW_SEQ: AtomicU64 = AtomicU64::new(1);

/// 从访达双击压缩包启动时，主窗口不弹出来：解压直接在包旁边跑，想看界面
/// 就点 Dock 图标（走 Reopen）。主窗在 tauri.conf 里是 visible=false，正常
/// 启动时由前端初始化完主动叫出来，这里只管「被文件唤起」这一种情况。
static OPENED_FROM_FINDER: AtomicBool = AtomicBool::new(false);

/// 进程启动时刻。`open -a Plico xxx.zip` 会顺手送一个 Reopen（"重新激活"），
/// Reopen 一到就把窗口显示出来，静默解压就白做了。所以启动后的一小段时间里
/// 不听 Reopen；真被唤起要开窗，用户点 Dock 图标就行（那时早就过了这段窗口）。
static STARTED_AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// 最近一次「有文件从外面丢进来」的时刻。访达双击除了送文件，还会把应用
/// 激活（Reopen），两者前后脚到；靠这个时间戳把那次激活和「用户点 Dock」区分开。
static LAST_FILE_OPEN: Mutex<Option<Instant>> = Mutex::new(None);


/// 设置面板单独开一个窗口（Keka 也是独立 Preferences 窗口），
/// 主窗口只有 340 宽，塞不下九项设置。
#[tauri::command]
fn open_settings(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(
        &app,
        "settings",
        tauri::WebviewUrl::App("index.html?view=settings".into()),
    )
    .title("Plico")
    .inner_size(380.0, 620.0)
    .min_inner_size(340.0, 420.0)
    .resizable(true)
    .build()
    .map(|_| ())
    .map_err(|err| err.to_string())
}

/// 主窗现在是不是露着的。前端用它判断「这次是不是访达双击进来的」：
/// 窗口藏着就说明用户没在应用里操作，解压该直接落到包的旁边。
#[tauri::command]
fn main_visible(app: tauri::AppHandle) -> bool {
    app.get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false)
}

/// 把主窗叫出来。隐藏启动时（双击压缩包）解到一半撞上加密包，
/// 密码框得有地方显示，不能让用户对着一个看不见的窗口发呆。
#[tauri::command]
fn show_main(app: tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// 打开归档浏览窗口（P7a）。
///
/// 只开一个：已经有 browse 就用现成的，换个包靠 `browse://open` 事件推过去，
/// 免得开一堆窗口各自持有一份归档缓存。
#[tauri::command]
fn open_browse(
    app: tauri::AppHandle,
    path: Option<String>,
) -> Result<(), String> {
    open_browse_window(&app, path.as_deref())
}

/// 开/复用浏览窗口。命令和 `plico://browse` 共用这一份，免得两处各写一遍。
pub fn open_browse_window(app: &tauri::AppHandle, path: Option<&str>) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("browse") {
        let _ = window.show();
        let _ = window.unminimize();
        if let Some(target) = path {
            let _ = window.emit("browse://open", target.to_string());
        }
        return Ok(());
    }
    if let Some(target) = path {
        if let Some(state) = app.try_state::<PendingOpen>() {
            if let Ok(mut slot) = state.0.lock() {
                slot.insert("browse".to_string(), target.to_string());
            }
        }
    }
    tauri::WebviewWindowBuilder::new(
        app,
        "browse",
        tauri::WebviewUrl::App("index.html?view=browse".into()),
    )
    .title("Plico")
    .inner_size(760.0, 540.0)
    .min_inner_size(520.0, 360.0)
    .resizable(true)
    .build()
    .map(|_| ())
    .map_err(|err| err.to_string())
}

/// 新开一个任务窗口（⌘N）。
///
/// 每个窗口各有自己的前端 store 与后端缓存槽，互不影响；带 `path` 时
/// 路径按窗口 label 暂存，由新窗口自己去取，避免两个窗口抢同一个待开路径。
#[tauri::command]
fn new_window(
    app: tauri::AppHandle,
    state: State<'_, PendingOpen>,
    path: Option<String>,
) -> Result<(), String> {
    let label = format!("win-{}", WINDOW_SEQ.fetch_add(1, Ordering::Relaxed));
    if let Some(target) = path.as_deref() {
        if let Ok(mut slot) = state.0.lock() {
            slot.insert(label.clone(), target.to_string());
        }
    }
    let builder = tauri::WebviewWindowBuilder::new(
        &app,
        &label,
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Plico")
    .inner_size(360.0, 430.0)
    .min_inner_size(340.0, 380.0)
    .title_bar_style(tauri::TitleBarStyle::Overlay)
    .hidden_title(true);
    #[cfg(target_os = "macos")]
    let builder = builder.traffic_light_position(tauri::LogicalPosition::new(13.0, 23.0));
    let window = builder
        .build()
        .map_err(|error| format!("打开新窗口失败：{error}"))?;
    #[cfg(target_os = "macos")]
    {
        chrome::align(&window);
        chrome::align_later(&window, 400);
    }
    Ok(())
}

/// 暂停 / 恢复一个任务。返回 false 表示后端已经没有这个 job（刚跑完）。
#[tauri::command]
fn pause_job(jobs: State<'_, Jobs>, job_id: String, paused: bool) -> bool {
    if let Ok(map) = jobs.0.lock() {
        if let Some(control) = map.get(&job_id) {
            control.paused.store(paused, Ordering::Relaxed);
            return true;
        }
    }
    false
}

#[tauri::command]
fn cancel_job(jobs: State<'_, Jobs>, job_id: String) -> bool {
    if let Ok(map) = jobs.0.lock() {
        if let Some(control) = map.get(&job_id) {
            // 取消顺手把暂停解掉，否则卡在暂停里永远收不到取消
            control.paused.store(false, Ordering::Relaxed);
            control.cancel.store(true, Ordering::Relaxed);
            return true;
        }
    }
    false
}

/// 用系统浏览器打开链接。只放行 http(s)，免得被拼进 file:// 之类的路径。
#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return Err("只能打开 http(s) 链接".to_string());
    }
    std::process::Command::new("open")
        .arg(trimmed)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("打开链接失败：{error}"))
}

/// 顶部菜单：中文，条目对齐 Keka（设置… / 检查更新 / 打开归档 / 标准编辑与窗口项）。
///
/// Tauri 的默认菜单是英文的 File/Edit/View/Window/Help，跟 Keka 的中文菜单对不上，
/// 所以整份自建：条目只留 Plico 真有的功能，别为了对齐塞一堆空菜单。
#[cfg(target_os = "macos")]
/// 返回主菜单和窗口、帮助两个子菜单：挂成 NSApp 的 windowsMenu / helpMenu 之后，
/// macOS 会自己往窗口菜单里补「填充、居中、移动与调整大小、全屏平铺」和窗口列表，
/// 往帮助菜单里补搜索框——这两块不用我们手写，也写不出系统那份。
struct BuiltMenu {
    menu: tauri::menu::Menu<tauri::Wry>,
    windows: tauri::menu::Submenu<tauri::Wry>,
    help: tauri::menu::Submenu<tauri::Wry>,
}

fn build_menu(app: &tauri::AppHandle) -> tauri::Result<BuiltMenu> {
    use tauri::menu::{
        AboutMetadataBuilder, MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder,
    };

    let info = app.package_info();
    let about = PredefinedMenuItem::about(
        app,
        Some("关于 Plico"),
        Some(
            AboutMetadataBuilder::new()
                .name(Some("Plico"))
                .version(Some(info.version.to_string()))
                .copyright(Some("© 2026 binsail"))
                .website(Some("https://github.com/BinMist/plico"))
                .website_label(Some("github.com/BinMist/plico"))
                .build(),
        ),
    )?;
    let check_update = MenuItemBuilder::with_id("check-update", "检查更新…").build(app)?;
    let preferences = MenuItemBuilder::with_id("open-settings", "设置…")
        .accelerator("CmdOrCtrl+,")
        .build(app)?;
    let services = PredefinedMenuItem::services(app, Some("服务"))?;
    let hide = PredefinedMenuItem::hide(app, Some("隐藏 Plico"))?;
    let hide_others = PredefinedMenuItem::hide_others(app, Some("隐藏其它"))?;
    let show_all = PredefinedMenuItem::show_all(app, Some("全部显示"))?;
    let quit = PredefinedMenuItem::quit(app, Some("退出 Plico"))?;

    let app_menu = SubmenuBuilder::new(app, "Plico")
        .item(&about)
        .item(&check_update)
        .separator()
        .item(&preferences)
        .separator()
        .item(&services)
        .separator()
        .item(&hide)
        .item(&hide_others)
        .item(&show_all)
        .separator()
        .item(&quit)
        .build()?;

    let open_archive = MenuItemBuilder::with_id("open-archive", "打开…")
        .accelerator("CmdOrCtrl+O")
        .build(app)?;
    let extract_to = MenuItemBuilder::with_id("extract-to", "解压到…")
        .accelerator("CmdOrCtrl+Shift+E")
        .build(app)?;
    let verify_archive = MenuItemBuilder::with_id("verify-archive", "校验归档…")
        .accelerator("CmdOrCtrl+Shift+K")
        .build(app)?;
    let pick_files = MenuItemBuilder::with_id("pick-files", "选择文件以压缩…")
        .accelerator("CmdOrCtrl+Shift+O")
        .build(app)?;
    let browse = MenuItemBuilder::with_id("browse-archive", "浏览归档…")
        .accelerator("CmdOrCtrl+B")
        .build(app)?;
    // 最近打开：条目来自 history.json，解压成功后写入，最多列 8 条
    let mut recent = SubmenuBuilder::new(app, "最近打开");
    let opened = history::load(app).opened;
    if opened.is_empty() {
        let empty = MenuItemBuilder::with_id("recent-empty", "没有记录")
            .enabled(false)
            .build(app)?;
        recent = recent.item(&empty);
    } else {
        for (index, item) in opened.iter().take(8).enumerate() {
            let entry = MenuItemBuilder::with_id(format!("recent:{index}"), &item.name)
                .build(app)?;
            recent = recent.item(&entry);
        }
    }
    let recent = recent.build()?;

    let close = PredefinedMenuItem::close_window(app, Some("关闭"))?;
    let file_menu = SubmenuBuilder::new(app, "文件")
        .item(&open_archive)
        .item(&extract_to)
        .item(&verify_archive)
        .item(&browse)
        .item(&recent)
        .item(&pick_files)
        .separator()
        .item(&close)
        .build()?;

    let undo = PredefinedMenuItem::undo(app, Some("撤销"))?;
    let redo = PredefinedMenuItem::redo(app, Some("重做"))?;
    let cut = PredefinedMenuItem::cut(app, Some("剪切"))?;
    let copy = PredefinedMenuItem::copy(app, Some("拷贝"))?;
    let paste = PredefinedMenuItem::paste(app, Some("粘贴"))?;
    let select_all = PredefinedMenuItem::select_all(app, Some("全选"))?;
    let edit_menu = SubmenuBuilder::new(app, "编辑")
        .item(&undo)
        .item(&redo)
        .separator()
        .item(&cut)
        .item(&copy)
        .item(&paste)
        .separator()
        .item(&select_all)
        .build()?;

    let minimize = PredefinedMenuItem::minimize(app, Some("最小化"))?;
    let maximize = PredefinedMenuItem::maximize(app, Some("缩放"))?;
    let bring_front = MenuItemBuilder::with_id("bring-front", "前置窗口").build(app)?;
    let window_menu = SubmenuBuilder::new(app, "窗口")
        .item(&minimize)
        .item(&maximize)
        .separator()
        .item(&bring_front)
        .build()?;

    let help_item = MenuItemBuilder::with_id("open-help", "Plico 帮助").build(app)?;
    let love = MenuItemBuilder::with_id("open-love", "给 Plico 一些 Love ♥").build(app)?;
    let thanks = MenuItemBuilder::with_id("open-thanks", "第三方组件").build(app)?;
    let help_menu = SubmenuBuilder::new(app, "帮助")
        .item(&help_item)
        .item(&love)
        .separator()
        .item(&thanks)
        .build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_menu)
        .item(&file_menu)
        .item(&edit_menu)
        .item(&window_menu)
        .item(&help_menu)
        .build()?;

    Ok(BuiltMenu {
        menu,
        windows: window_menu,
        help: help_menu,
    })
}

/// 菜单点击：能直连后端的直连，需要前端的（选文件、弹更新卡）走事件。
#[cfg(target_os = "macos")]
fn on_menu_click(app: &tauri::AppHandle, id: &str) {
    match id {
        "check-update" => {
            let _ = app.emit_to("main", "menu://check-update", ());
        }
        "open-settings" => {
            let _ = open_settings(app.clone());
        }
        "open-archive" => {
            let _ = app.emit_to("main", "menu://open-archive", ());
        }
        "browse-archive" => {
            let _ = app.emit_to("main", "menu://browse-archive", ());
        }
        "verify-archive" => {
            let _ = app.emit_to("main", "menu://verify-archive", ());
        }
        "extract-to" => {
            let _ = app.emit_to("main", "menu://extract-to", ());
        }
        "pick-files" => {
            let _ = app.emit_to("main", "menu://pick-files", ());
        }
        // 最近打开：菜单里只带序号，路径现取，避免菜单把整条历史抄一遍
        id if id.starts_with("recent:") => {
            let Ok(index) = id["recent:".len()..].parse::<usize>() else {
                return;
            };
            let Some(item) = history::load(app).opened.get(index).cloned() else {
                return;
            };
            let _ = app.emit_to("main", "plico://open", item.path);
        }
        "open-love" => {
            let _ = std::process::Command::new("open")
                .arg("https://github.com/BinMist/plico")
                .spawn();
        }
        "open-thanks" => {
            let _ = std::process::Command::new("open")
                .arg("https://github.com/BinMist/plico#第三方组件")
                .spawn();
        }
        "bring-front" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
        "open-help" => {
            let _ = std::process::Command::new("open")
                .arg("https://github.com/BinMist/plico#readme")
                .spawn();
        }
        _ => {}
    }
}

/// 重建顶部菜单（「最近打开」变了就得重来一遍）。
///
/// 解压/压缩跑在后台线程，而 `set_menu` 必须回主线程做，所以绕一趟。
#[cfg(target_os = "macos")]
fn refresh_menu(app: &tauri::AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Ok(built) = build_menu(&handle) else { return };
        let _ = handle.set_menu(built.menu);
        let _ = built.windows.set_as_windows_menu_for_nsapp();
        let _ = built.help.set_as_help_menu_for_nsapp();
    });
}

#[cfg(not(target_os = "macos"))]
fn refresh_menu(_app: &tauri::AppHandle) {}

/// 检查更新：网络请求放到阻塞线程里，别卡住 UI。
#[tauri::command]
async fn check_update(app: tauri::AppHandle) -> Result<update::UpdateInfo, String> {
    let current = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || update::check(&current))
        .await
        .map_err(|error| format!("检查更新失败：{error}"))?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        // 条目拖到访达：插件把文件列表交给系统的拖拽会话
        .plugin(tauri_plugin_drag::init())
        .manage(PendingOpen::default())
        .manage(PendingFiles::default())
        .manage(Jobs::default())
        .manage(Conflicts::default())
        .manage(ArchiveCache::default())
        .setup(|app| {
            // 顶部菜单整份自建，中文条目（默认那份是英文的 File/Edit/View）
            #[cfg(target_os = "macos")]
            {
                let built = build_menu(app.handle())?;
                app.set_menu(built.menu)?;
                // 交给系统当窗口菜单 / 帮助菜单，系统自带的几项（填充、居中、窗口列表、搜索框）才会齐
                let _ = built.windows.set_as_windows_menu_for_nsapp();
                let _ = built.help.set_as_help_menu_for_nsapp();
            }
            // Finder「服务」菜单的两个入口：解压到此处 / 压缩为 zip
            #[cfg(target_os = "macos")]
            services::install(app.handle());
            // 应用内更新是整包替换，pkd 那边会把新 appex 当成「未启用」；
            // 换过版本就重新登记一次（只在版本变化时动，不抢用户的开关）
            #[cfg(target_os = "macos")]
            extensions::ensure(app.handle());
            // 自绘标题栏：红绿灯跟头部那一行居中对齐
            #[cfg(target_os = "macos")]
            {
                use tauri::Manager;
                for label in ["main", "browse"] {
                    if let Some(window) = app.get_webview_window(label) {
                        chrome::align(&window);
                        chrome::align_later(&window, 400);
                    }
                }
            }
            // 语言要先定下来：Rust 侧发提示时也要按它选词
            prefs::set_locale(prefs::resolve(&prefs::load(app.handle()).locale).to_string());
            // 清临时拖拽目录不阻塞窗口出现，丢到后台线程；保留天数由偏好决定
            let keep_days = prefs::load(app.handle()).temp_keep_days;
            if keep_days > 0 {
                std::thread::spawn(move || {
                    let age = std::time::Duration::from_secs(u64::from(keep_days) * 86_400);
                    cleanup_drag_cache(age);
                    cleanup_split_cache(age);
                });
            }
            // 双击压缩包时窗口不该抢镜：默认隐藏，稍等一会儿确认「不是被文件
            // 唤起」再把主窗显示出来。真被唤起时 Opened 事件会先把这个标记立起来。
            {
                let _ = STARTED_AT.set(Instant::now());
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    // 只是兜底：正常情况下前端初始化完会主动把窗口叫出来
                    //（它才知道待处理列表是不是空的），这里防的是 webview 挂了
                    std::thread::sleep(Duration::from_millis(5000));
                    if OPENED_FROM_FINDER.load(Ordering::SeqCst) {
                        return;
                    }
                    let Some(window) = handle.get_webview_window("main") else { return };
                    let _ = window.show();
                    let _ = window.set_focus();
                    #[cfg(target_os = "macos")]
                    chrome::align_later(&window, 400);
                });
            }
            if let Some(path) = std::env::args().skip(1).find(|arg| !arg.starts_with('-')) {
                // 命令行/深链带路径启动，和访达双击是一回事：窗口别弹
                OPENED_FROM_FINDER.store(true, Ordering::SeqCst);
                if let Some(state) = app.try_state::<PendingOpen>() {
                    if let Ok(mut slot) = state.0.lock() {
                        slot.insert("main".to_string(), path);
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            archive_info,
            archive_list,
            archive_paths,
            archive_entry,
            open_entry_externally,
            archive_neighbor,
            reveal_in_finder,
            copy_to_clipboard,
            prepare_drag,
            take_pending_open,
            take_pending_files,
            open_browse,
            show_main,
            main_visible,
            extract_archive,
            create_archive,
            resolve_archive_path,
            verify_archive,
            jobs_pending,
            jobs_resume,
            jobs_drop,
            notification_permission,
            rar_available,
            open_notification_settings,
            cancel_job,
            pause_job,
            answer_conflict,
            archive_properties,
            history_list,
            history_clear,
            new_window,
            open_settings,
            prefs_get,
            prefs_set,
            presets_list,
            presets_save,
            presets_delete,
            password_saved,
            password_save,
            password_clear,
            check_update,
            open_external_url
        ])
        .on_menu_event(|app, event| {
            #[cfg(target_os = "macos")]
            on_menu_click(app, event.id().as_ref());
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        })
        .build(tauri::generate_context!())
        .expect("启动 Plico 失败");

    // Finder 扩展走 `plico://` 唤起主程序做事，这里接住
    app.run(|handle, event| {
        // 窗口高度变了，红绿灯的居中位置得跟着重算（自绘标题栏才需要）
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Resized(_),
            ..
        } = &event
        {
            if label == "main" || label.starts_with("win-") {
                if let Some(window) = handle.get_webview_window(label) {
                    chrome::align(&window);
                }
            }
        }
        if let tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } = &event
        {
            if let Some(cache) = handle.try_state::<ArchiveCache>() {
                drop_window_cache(&cache, label);
            }
            if let Some(state) = handle.try_state::<PendingOpen>() {
                if let Ok(mut slot) = state.0.lock() {
                    slot.remove(label);
                }
            }
        }
        if let tauri::RunEvent::Reopen { .. } = event {
            // 启动那一瞬的 Reopen 是 `open -a` 顺手送的，不是用户点 Dock
            let early = STARTED_AT
                .get()
                .map(|at| at.elapsed() < Duration::from_millis(2500))
                .unwrap_or(false);
            if early {
                return;
            }
            // 双击压缩包顺带的那次激活：文件刚进来，别把窗口顶出来
            let just_opened = LAST_FILE_OPEN
                .lock()
                .ok()
                .and_then(|slot| *slot)
                .map(|at| at.elapsed() < Duration::from_millis(1500))
                .unwrap_or(false);
            if just_opened {
                return;
            }
            if let Some(window) = handle.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
                #[cfg(target_os = "macos")]
                chrome::align_later(&window, 120);
            }
        }
        if let tauri::RunEvent::Opened { urls } = event {
            for url in urls {
                match url.scheme() {
                    "plico" => urlcmd::handle(handle, &url),
                    // Finder 里「用 Plico 打开」、拖到 Dock 图标，走的都是 file:// 的 open 事件
                    "file" => {
                        let Ok(path) = url.to_file_path() else { continue };
                        let path = path.to_string_lossy().to_string();
                        if let Some(state) = handle.try_state::<PendingFiles>() {
                            if let Ok(mut queue) = state.0.lock() {
                                queue.push(path);
                            }
                        }
                        // 主窗此刻还藏着（或者压根还没建出来——Opened 会比 setup
                        // 更早到），说明这次是「双击压缩包」进来的：窗口保持不出现，
                        // 前端收到 silent=true 就把包直接解到它旁边。
                        let silent = match handle.get_webview_window("main") {
                            Some(main) => !main.is_visible().unwrap_or(false),
                            None => true,
                        };
                        if silent {
                            OPENED_FROM_FINDER.store(true, Ordering::SeqCst);
                        }
                        if let Ok(mut slot) = LAST_FILE_OPEN.lock() {
                            *slot = Some(Instant::now());
                        }
                        // 只发一个「有东西进来了」的信号，内容由前端整批取走
                        if let Some(window) = urlcmd::active_window(handle) {
                            let _ = window.emit("plico://pending", silent);
                        }
                    }
                    _ => {}
                }
            }
        }
    });
}
#[cfg(test)]
mod tests {
    /// 回归：换了归档之后（条目数变少），行号缓存必须失效，否则 archive_list 越界崩溃。
    #[test]
    fn view_cache_is_per_archive() {
        fn archive(path: &str, n: usize) -> CachedArchive {
            let entries: Vec<plico_core::Entry> = (0..n)
                .map(|i| plico_core::Entry {
                    path: format!("f{i}.txt"),
                    size: i as u64,
                    compressed: i as u64,
                    mtime: None,
                    mode: None,
                    is_dir: false,
                    encrypted: false,
                })
                .collect();
            let info = plico_core::ArchiveInfo::new(plico_core::Format::Zip, &entries);
            CachedArchive {
                path: path.to_string(),
                info,
                entries,
                locked: false,
                unlocked: false,
            }
        }

        let cache = ArchiveCache::default();
        let big = archive("/tmp/big.zip", 8);
        let small = archive("/tmp/small.zip", 5);

        let first = view_indices(&cache, "main", &big, "", None, false, &[]);
        assert_eq!(first.len(), 8);

        // 同一个 query/sort/desc，换了包就必须重新算
        let second = view_indices(&cache, "main", &small, "", None, false, &[]);
        assert_eq!(second.len(), 5);
        assert!(second.iter().all(|&i| i < small.entries.len()));
    }

    use super::*;

    fn archive_with(entries: &[(&str, u64, u64)]) -> CachedArchive {
        let info = ArchiveInfo {
            format: "zip".to_string(),
            entry_count: entries.len(),
            total_size: entries.iter().map(|e| e.1).sum(),
            total_compressed: entries.iter().map(|e| e.2).sum(),
            encrypted: false,
            header_encrypted: false,
        };
        CachedArchive {
            path: "/tmp/fake.zip".to_string(),
            info,
            locked: false,
            unlocked: false,
            entries: entries
                .iter()
                .map(|(path, size, compressed)| {
                    let mut entry = Entry::file(*path, *size);
                    entry.compressed = *compressed;
                    entry
                })
                .collect(),
        }
    }

    fn order(cache: &ArchiveCache, archive: &CachedArchive, query: &str, sort: Option<&str>, desc: bool) -> Vec<String> {
        order_in(cache, "main", archive, query, sort, desc)
    }

    fn order_in(
        cache: &ArchiveCache,
        label: &str,
        archive: &CachedArchive,
        query: &str,
        sort: Option<&str>,
        desc: bool,
    ) -> Vec<String> {
        view_indices(cache, label, archive, query, sort, desc, &[])
            .iter()
            .map(|&i| archive.entries[i].path.clone())
            .collect()
    }

    /// 多窗口的核心约束：两个窗口看不同归档，行号缓存不能互相污染。
    #[test]
    fn view_cache_is_per_window() {
        let cache = ArchiveCache::default();
        let big = archive_with(&[("a", 1, 1), ("b", 2, 2), ("c", 3, 3)]);
        let small = archive_with(&[("x", 1, 1)]);

        assert_eq!(order_in(&cache, "main", &big, "", None, false).len(), 3);
        assert_eq!(order_in(&cache, "win-1", &small, "", None, false).len(), 1);
        // 回到 main，仍是它自己那份
        assert_eq!(order_in(&cache, "main", &big, "", None, false).len(), 3);

        drop_window_cache(&cache, "win-1");
        assert_eq!(order_in(&cache, "main", &big, "", None, false).len(), 3);
    }

    #[test]
    fn view_keeps_archive_order_by_default() {
        let cache = ArchiveCache::default();
        let archive = archive_with(&[("b.txt", 2, 2), ("a.txt", 1, 1), ("c.txt", 3, 3)]);
        assert_eq!(order(&cache, &archive, "", None, false), ["b.txt", "a.txt", "c.txt"]);
    }

    #[test]
    fn view_sorts_by_name_and_size_with_direction() {
        let cache = ArchiveCache::default();
        let archive = archive_with(&[("b.txt", 30, 3), ("a.txt", 10, 1), ("c.txt", 20, 2)]);

        assert_eq!(order(&cache, &archive, "", Some("name"), false), ["a.txt", "b.txt", "c.txt"]);
        assert_eq!(order(&cache, &archive, "", Some("name"), true), ["c.txt", "b.txt", "a.txt"]);
        assert_eq!(order(&cache, &archive, "", Some("size"), false), ["a.txt", "c.txt", "b.txt"]);
        assert_eq!(order(&cache, &archive, "", Some("size"), true), ["b.txt", "c.txt", "a.txt"]);
    }

    #[test]
    fn view_filters_case_insensitively() {
        let cache = ArchiveCache::default();
        let archive = archive_with(&[("Docs/Readme.MD", 1, 1), ("photos/a.jpg", 1, 1)]);

        assert_eq!(order(&cache, &archive, "readme", None, false), ["Docs/Readme.MD"]);
        assert_eq!(order(&cache, &archive, "PHOTOS", None, false), ["photos/a.jpg"]);
        assert!(order(&cache, &archive, "nope", None, false).is_empty());
    }
}
