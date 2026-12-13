//! Finder「服务」菜单接入。
//!
//! 右击文件 → 服务 → 「用 Plico 解压到此处」/「压缩为 zip」时，LaunchServices 会给
//! 本进程发 Apple Event，NSApplication 在响应链里找 `extractHere:userData:error:`
//! 这类方法。Tauri 没有现成的挂载点，所以这里用 objc runtime 直接给 NSApplication
//! 类补上两个方法——只作用于本进程，不改系统里的任何东西。
//!
//! 方法体必须立刻返回（主线程不能卡），所以只做一件事：把路径抄出来丢给后台线程，
//! 干完用 `service://result` 事件告诉界面。

use std::ffi::{c_char, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use plico_core::{ConflictPolicy, ExtractOptions, Format};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const ACTION_EXTRACT: &str = "extract";
const ACTION_CREATE: &str = "create";

#[derive(Debug, Clone, Serialize)]
pub struct ServiceResult {
    pub action: String,
    /// 成功处理的项数
    pub ok: usize,
    /// 失败的项：`文件名：原因`
    pub failed: Vec<String>,
    /// 给界面直接显示的一句话
    pub message: String,
}

static APP: OnceLock<AppHandle> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    /// 把对象注册成名为 `name` 的服务提供者。不调用它的话，NSApplication 不会打开
    /// 服务端口，LaunchServices 会报 “never opened its Services port”。
    fn NSRegisterServicesProvider(provider: *mut c_void, name: *mut c_void);
    fn class_addMethod(
        cls: *mut c_void,
        name: *mut c_void,
        imp: *const c_void,
        types: *const c_char,
    ) -> bool;
    fn objc_msgSend();
}

// 同一个符号，按调用形状各取一次。objc_msgSend 的约定就是“参数与返回值决定怎么用”，
// 声明一个变参版本反而不可移植。
type Msg0 = extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
type MsgU = extern "C" fn(*mut c_void, *mut c_void) -> usize;
type Msg1 = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> *mut c_void;
type MsgC = extern "C" fn(*mut c_void, *mut c_void, *const c_char) -> *mut c_void;

fn msg0(obj: *mut c_void, sel: *mut c_void) -> *mut c_void {
    unsafe { std::mem::transmute::<*const (), Msg0>(objc_msgSend as *const ())(obj, sel) }
}

fn msg_usize(obj: *mut c_void, sel: *mut c_void) -> usize {
    unsafe { std::mem::transmute::<*const (), MsgU>(objc_msgSend as *const ())(obj, sel) }
}

fn msg1(obj: *mut c_void, sel: *mut c_void, arg: *mut c_void) -> *mut c_void {
    unsafe { std::mem::transmute::<*const (), Msg1>(objc_msgSend as *const ())(obj, sel, arg) }
}

fn msg_str(obj: *mut c_void, sel: *mut c_void, arg: &CStr) -> *mut c_void {
    unsafe { std::mem::transmute::<*const (), MsgC>(objc_msgSend as *const ())(obj, sel, arg.as_ptr()) }
}

fn sel(name: &CStr) -> *mut c_void {
    unsafe { sel_registerName(name.as_ptr()) }
}

/// 注册两个服务方法。重复调用无害（类上已经存在同名方法时 class_addMethod 返回 false）。
pub fn install(app: &AppHandle) {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let _ = APP.set(app.clone());

    unsafe {
        let cls = objc_getClass(c"NSApplication".as_ptr());
        if cls.is_null() {
            return;
        }
        // v = void, @ = self, : = _cmd, @ = NSPasteboard *, @ = NSString *,
        // ^@ = NSString **（error 出参）
        let types = c"v@:@@^@".as_ptr();
        let _ = class_addMethod(
            cls,
            sel(c"extractHere:userData:error:"),
            extract_handler as *const c_void,
            types,
        );
        let _ = class_addMethod(
            cls,
            sel(c"createZip:userData:error:"),
            create_handler as *const c_void,
            types,
        );

        // 端口名必须和 Info.plist 里的 NSPortName 一致
        let nsapp = msg0(cls, sel(c"sharedApplication"));
        if !nsapp.is_null() {
            let name = msg_str(
                objc_getClass(c"NSString".as_ptr()),
                sel(c"stringWithUTF8String:"),
                c"Plico",
            );
            NSRegisterServicesProvider(nsapp, name);
        }
    }
}

unsafe extern "C-unwind" fn extract_handler(
    _this: *mut c_void,
    _cmd: *mut c_void,
    pboard: *mut c_void,
    _user_data: *mut c_void,
    _error: *mut c_void,
) {
    dispatch(ACTION_EXTRACT, pboard);
}

unsafe extern "C-unwind" fn create_handler(
    _this: *mut c_void,
    _cmd: *mut c_void,
    pboard: *mut c_void,
    _user_data: *mut c_void,
    _error: *mut c_void,
) {
    dispatch(ACTION_CREATE, pboard);
}

fn dispatch(action: &'static str, pboard: *mut c_void) {
    let paths = unsafe { pasteboard_paths(pboard) };
    if paths.is_empty() {
        return;
    }
    let app = APP.get().cloned();
    std::thread::spawn(move || {
        let lang = APP.get().map(|app| crate::prefs::locale(app)).unwrap_or_else(|| "zh".to_string());
        let result = run(action, &paths, &lang);
        if let Some(app) = app {
            let _ = app.emit("service://result", result);
            // 干完活闪一下 Dock，别抢焦点（用户明确要求后台跑）
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        }
    });
}

/// 从粘贴板取 `NSFilenamesPboardType` 里的绝对路径（Finder 一直在用这个老类型，
/// 比 `readObjectsForClasses:` 少绕一层，也不需要 NSURL 的类对象）。
unsafe fn pasteboard_paths(pboard: *mut c_void) -> Vec<PathBuf> {
    if pboard.is_null() {
        return Vec::new();
    }
    let key = msg_str(
        objc_getClass(c"NSString".as_ptr()),
        sel(c"stringWithUTF8String:"),
        c"NSFilenamesPboardType",
    );
    let list = msg1(pboard, sel(c"propertyListForType:"), key);
    if list.is_null() {
        return Vec::new();
    }

    let count = msg_usize(list, sel(c"count"));
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let item = msg1(list, sel(c"objectAtIndex:"), index as *mut c_void);
        if item.is_null() {
            continue;
        }
        let utf8 = msg0(item, sel(c"UTF8String"));
        if utf8.is_null() {
            continue;
        }
        if let Ok(text) = CStr::from_ptr(utf8 as *const c_char).to_str() {
            out.push(PathBuf::from(text));
        }
    }
    out
}

/// 干活的部分。抽成纯函数，方便测试里直接调。
pub fn run(action: &str, paths: &[PathBuf], lang: &str) -> ServiceResult {
    let mut ok = 0usize;
    let mut failed: Vec<String> = Vec::new();
    let mut targets: Vec<PathBuf> = Vec::new();

    for path in paths {
        let outcome = match action {
            ACTION_CREATE => create_one(path).map(|dest| targets.push(dest)),
            _ => extract_one(path).map(|dest| targets.push(dest)),
        };
        match outcome {
            Ok(()) => ok += 1,
            Err(reason) => failed.push(format!(
                "{}{}{}",
                label(path),
                if lang == "zh" { "：" } else { ": " },
                reason
            )),
        }
    }

    let message = summarize(action, ok, &failed, lang);
    ServiceResult {
        action: action.to_string(),
        ok,
        failed,
        message,
    }
}

fn summarize(action: &str, ok: usize, failed: &[String], lang: &str) -> String {
    let zh = lang == "zh";
    let mut text = match (action, ok, zh) {
        (ACTION_CREATE, 0, true) => "压缩失败".to_string(),
        (ACTION_CREATE, 0, false) => "Compression failed".to_string(),
        (ACTION_CREATE, n, true) => format!("已压缩 {n} 项为 zip"),
        (ACTION_CREATE, n, false) => format!("Compressed {n} item(s) to zip"),
        (_, 0, true) => "解压失败".to_string(),
        (_, 0, false) => "Extraction failed".to_string(),
        (_, n, true) => format!("已解压 {n} 个归档"),
        (_, n, false) => format!("Extracted {n} archive(s)"),
    };
    if let Some(first) = failed.first() {
        if failed.len() == 1 {
            text.push_str(&format!("{}{first}", if zh { "；" } else { "; " }));
        } else if zh {
            text.push_str(&format!("；{} 项失败（{first} 等）", failed.len()));
        } else {
            text.push_str(&format!("; {} failed ({first} etc.)", failed.len()));
        }
    }
    text
}

fn label(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string())
}

/// 解压到旁边的同名目录，已有同名目录就加序号，不覆盖。
fn extract_one(path: &Path) -> Result<PathBuf, String> {
    if !path.is_file() {
        return Err("不是文件".to_string());
    }
    if matches!(plico_formats::detect_format(path), Format::Unknown | Format::Rar) {
        return Err("不是可解压的归档".to_string());
    }

    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| "路径没有文件名".to_string())?;
    // tar.gz 这类复合后缀，stem 会只留 "a.tar"，把 .tar 也剥掉才和 Finder 一致
    let dir_name = strip_archive_ext(&stem);
    // unique_path 的语义是“加序号”，只在真的撞名时才用
    let base = parent.join(&dir_name);
    let dest = if base.exists() { plico_core::unique_path(&base) } else { base };

    let mut options = ExtractOptions::new(&dest);
    options.conflict = ConflictPolicy::Rename;

    match plico_formats::extract(path, &options, &mut |_| {}, &|| false) {
        Ok(_) => Ok(dest),
        Err(plico_core::PlicoError::PasswordRequired) | Err(plico_core::PlicoError::BadPassword) => {
            Err("需要密码，请在 Plico 里打开输入".to_string())
        }
        Err(err) => {
            // 失败时别留半截目录
            let _ = std::fs::remove_dir_all(&dest);
            Err(err.to_string())
        }
    }
}

fn strip_archive_ext(stem: &str) -> String {
    let lower = stem.to_ascii_lowercase();
    for ext in [".tar", ".tbz2", ".txz", ".tzst"] {
        if lower.ends_with(ext) {
            return stem[..stem.len() - ext.len()].to_string();
        }
    }
    stem.to_string()
}

/// 在源旁边生成 `<名字>.zip`；文件夹得到 `folder.zip`，文件得到 `a.txt.zip`（同 Finder）。
fn create_one(path: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err("文件已不存在".to_string());
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("/"));
    let name = label(path);
    let dest = parent.join(format!("{name}.zip"));

    let options = plico_formats::CreateOptions {
        format: plico_formats::OutputFormat::Zip,
        level: 6,
        preserve_mode: true,
        solid: false,
        header_encryption: false,
        symlinks: plico_formats::SymlinkPolicy::Skip,
        password: None,
        split: None,
        exclude_mac: true,
        delete_source: false,
        each: false,
        verify: false,
    };

    plico_formats::create(&dest, &[path.to_path_buf()], &options, &mut |_| {}, &|| false)
        .map(|report| report.dest)
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("plico-svc-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn extracts_next_to_archive_without_overwriting() {
        let dir = temp_dir("extract");
        let archive = dir.join("box.zip");
        let src = dir.join("note.txt");
        std::fs::write(&src, b"hello service").unwrap();
        plico_formats::create(
            &archive,
            &[src],
            &plico_formats::CreateOptions::default(),
            &mut |_| {},
            &|| false,
        )
        .unwrap();

        let first = run(ACTION_EXTRACT, &[archive.clone()], "zh");
        assert_eq!(first.ok, 1, "{}", first.message);
        assert_eq!(std::fs::read(dir.join("box/note.txt")).unwrap(), b"hello service");

        // 再来一次：同名目录要加序号，不能覆盖已有内容
        std::fs::write(dir.join("box/note.txt"), b"keep me").unwrap();
        let second = run(ACTION_EXTRACT, &[archive], "zh");
        assert_eq!(second.ok, 1);
        assert_eq!(std::fs::read(dir.join("box/note.txt")).unwrap(), b"keep me");
        assert!(dir.join("box (1)/note.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compresses_selection_to_sibling_zip() {
        let dir = temp_dir("create");
        let folder = dir.join("docs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), b"aaa").unwrap();

        let result = run(ACTION_CREATE, &[folder], "zh");
        assert_eq!(result.ok, 1, "{}", result.message);
        assert!(dir.join("docs.zip").exists());

        // 第二次压缩同一目录：加序号，不动原来那个
        let again = run(ACTION_CREATE, &[dir.join("docs")], "zh");
        assert_eq!(again.ok, 1);
        assert!(dir.join("docs (1).zip").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_unsupported_selection_instead_of_failing_silently() {
        let dir = temp_dir("bad");
        let plain = dir.join("readme.md");
        std::fs::write(&plain, b"# hi").unwrap();

        let result = run(ACTION_EXTRACT, &[plain], "zh");
        assert_eq!(result.ok, 0);
        assert_eq!(result.failed.len(), 1);
        assert!(result.message.contains("readme.md"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}