//! 自绘标题栏时把红绿灯摆到头部那一行的正中。
//!
//! 主窗口用的是 `titleBarStyle: Overlay` + `hiddenTitle`：标题栏整块交给前端，
//! 右上角的格式按钮在一条 46pt 高的头部里垂直居中。系统默认把三颗按钮贴在窗口
//! 顶端（`trafficLightPosition` 只能给个静态坐标，窗口变高时也不跟），看起来就
//! 比右侧按钮高一截。这里按「头部高度 / 2」直接算它们的垂直中心，窗口缩放后重算。

use std::ffi::c_void;

/// 头部高度，与 `KekaWindow.vue` 里 `.keka-head { height: 46px }` 保持一致。
const HEADER_HEIGHT: f64 = 46.0;

/// 三个标准按钮在 AppKit 里的编号：close / miniaturize / zoom。
const BUTTONS: [isize; 3] = [0, 1, 2];

/// 延后一点再摆一次。
///
/// 窗口刚建出来时 AppKit 还没做完标题栏布局，`setFrame` 会被随后的 layout 覆盖，
/// 所以首次摆放要等窗口真正上屏；之后再靠 `Resized` 事件跟着窗口高度重算。
pub fn align_later(window: &tauri::WebviewWindow, delay_ms: u64) {
    let target = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        let handle = target.clone();
        let _ = target.run_on_main_thread(move || align(&handle));
    });
}

pub fn align(window: &tauri::WebviewWindow) {
    let Ok(ptr) = window.ns_window() else {
        return;
    };
    // SAFETY: `ns_window()` 返回的是当前窗口的 NSWindow 指针，活在主线程上，
    // 这里只读 frame、按原宽度改纵向位置，不持有也不释放它。
    unsafe { align_raw(ptr) }
}

unsafe fn align_raw(ns_window: *mut c_void) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_foundation::NSRect;

    let ns_window = ns_window as *mut AnyObject;
    let window_frame: NSRect = msg_send![ns_window, frame];
    // 目标：按钮中心落在窗口顶部往下 HEADER_HEIGHT / 2 处
    let target_center = HEADER_HEIGHT / 2.0;

    for tag in BUTTONS {
        let button: *mut AnyObject = msg_send![ns_window, standardWindowButton: tag];
        if button.is_null() {
            continue;
        }
        let superview: *mut AnyObject = msg_send![button, superview];
        if superview.is_null() {
            continue;
        }
        let mut frame: NSRect = msg_send![button, frame];
        // AppKit 原点在左下角，而标题栏容器未必贴着窗口顶端（macOS 26 的容器
        // 比窗口顶还低几 pt），所以不能只按容器高度算，先摆一次再量一次误差修正。
        for _ in 0..2 {
            let in_window: NSRect = msg_send![
                superview,
                convertRect: frame,
                toView: std::ptr::null_mut::<AnyObject>()
            ];
            let center_from_top =
                window_frame.size.height - (in_window.origin.y + in_window.size.height / 2.0);
            let delta = center_from_top - target_center;
            if delta.abs() < 0.25 {
                break;
            }
            frame.origin.y += delta;
            let _: () = msg_send![button, setFrame: frame];
        }
        // 横向仍然跟着 tao 那边设的 trafficLightPosition，这里不动 x

    }
}
