//! 应用内更新之后重新登记访达扩展。
//!
//! 为什么需要这个：Tauri 的自动更新是「整包替换」——把新 `.app` 写到原位再重启。
//! 包里的 appex 跟着换了，但 pkd 那边记的还是旧 bundle 的记录，实测更新完
//! 快速预览扩展会掉成「未启用」（`pluginkit -m` 里少一个 `+`），空格预览直接失效。
//! 命令行装的（`install-app.sh`）不会，因为脚本自己跑了 `lsregister` + `pluginkit -a`。
//!
//! 这里只在「版本号与上次登记过的不一样」时动一次：用户手动关掉的扩展不会被
//! 每次启动重新打开，只有真换了版本（也就是刚更新过）才重新登记并启用。

use std::path::PathBuf;
use std::process::{Command, Stdio};

const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
const EXTENSIONS: [(&str, &str); 2] = [
    ("app.plico.desktop.FinderSync", "PlicoFinderSync.appex"),
    ("app.plico.desktop.quicklook", "PlicoQuickLook.appex"),
];

pub fn ensure(app: &tauri::AppHandle) {
    let version = app.package_info().version.to_string();
    let Some(marker) = marker_path(app) else {
        return;
    };
    if std::fs::read_to_string(&marker).map(|s| s.trim() == version).unwrap_or(false) {
        return;
    }
    let Some(bundle) = bundle_dir(app) else {
        // 直接从 `target/debug/plico` 跑的时候没有 .app，也就没有 appex 要登记
        return;
    };

    // 丢到后台：pkd 可能要一两秒，别卡住窗口出现
    std::thread::spawn(move || {
        register(&bundle);
        if let Some(parent) = marker.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&marker, version);
    });
}

fn marker_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    use tauri::Manager;
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join("extensions-version"))
}

/// 可执行文件在 `<X>.app/Contents/MacOS/plico` 时，`<X>.app` 就是要登记的包。
fn bundle_dir(app: &tauri::AppHandle) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos = exe.parent()?; // Contents/MacOS
    if macos.file_name()?.to_string_lossy() != "MacOS" {
        return None;
    }
    let contents = macos.parent()?; // Contents
    if contents.file_name()?.to_string_lossy() != "Contents" {
        return None;
    }
    let bundle = contents.parent()?; // X.app
    let plugins = contents.join("PlugIns");
    if !plugins.is_dir() {
        return None;
    }
    Some(bundle.to_path_buf())
}

fn register(bundle: &std::path::Path) {
    let plugins = bundle.join("Contents").join("PlugIns");

    // 先让 LaunchServices 认识宿主：顺序反了 pkd 会报一句误导性的 SIP 错误
    run(LSREGISTER, &["-f"], bundle.to_string_lossy().as_ref());

    for (id, item) in EXTENSIONS {
        let path = plugins.join(item);
        if !path.is_dir() {
            continue;
        }
        run("pluginkit", &["-a"], path.to_string_lossy().as_ref());
        // 更新后 pkd 会把新记录当成「未启用」，这里显式打开
        run("pluginkit", &["-e", "use", "-i", id], "");
    }

    // 快速预览的缓存按 bundle 版本记，不刷一遍会继续用旧缩略图
    run("qlmanage", &["-r"], "");
}

/// 跑一条系统工具；失败就算了——扩展登记不上不该拦住应用启动。
fn run(program: &str, args: &[&str], last: &str) {
    let mut command = Command::new(program);
    for arg in args {
        command.arg(arg);
    }
    if !last.is_empty() {
        command.arg(last);
    }
    let _ = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}