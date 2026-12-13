//! 系统通知的授权状态。
//!
//! tauri-plugin-notification 在桌面端把 `permission_state()` 固定成 Granted，
//! 但 macOS 上用户拒过一次之后系统会一直静默吞掉通知，应用自己完全看不出来。
//! 这里直接问 UNUserNotificationCenter 要真实状态，设置面板据此提示用户去开权限。

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2_foundation::NSError;
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNNotificationSettings, UNUserNotificationCenter,
};

/// `granted` / `denied` / `undetermined` / `other`
pub fn status() -> String {
    let center = unsafe { UNUserNotificationCenter::currentNotificationCenter() };
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
        let status = unsafe { settings.as_ref().authorizationStatus() };
        let _ = tx.send(status);
    });
    unsafe { center.getNotificationSettingsWithCompletionHandler(&handler) };

    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(status) if status == UNAuthorizationStatus::Authorized => "granted".into(),
        Ok(status) if status == UNAuthorizationStatus::Denied => "denied".into(),
        Ok(status) if status == UNAuthorizationStatus::NotDetermined => "undetermined".into(),
        Ok(_) => "other".into(),
        Err(_) => "other".into(),
    }
}

/// 主动弹一次系统授权框；已经拒过的话系统不会再弹，调用方要引导去系统设置。
pub fn request() -> String {
    let center = unsafe { UNUserNotificationCenter::currentNotificationCenter() };
    let (tx, rx) = mpsc::channel();
    let handler = RcBlock::new(move |granted: objc2::runtime::Bool, _error: *mut NSError| {
        let _ = tx.send(granted.as_bool());
    });
    let options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
    unsafe { center.requestAuthorizationWithOptions_completionHandler(options, &handler) };

    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(true) => "granted".into(),
        Ok(false) => status(),
        Err(_) => status(),
    }
}

/// 打开「系统设置 → 通知」，用户拒过之后只能在这里改。
pub fn open_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        .spawn();
}
